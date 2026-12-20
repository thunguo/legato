use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use legato_db::{NewAttentionItem, Store};
use legato_gateway::{
    AgentGatewayBinding, FailoverPolicyMode as GwFailoverPolicyMode, classify_cli_failure,
};
use legato_protocol::{
    AgentSelection, AttentionAskMode, AttentionAskParams, AttentionAskResult, AttentionAskStatus,
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionSummary,
    AttentionSummaryOutcome, AttentionSummaryState, EntityReference, ErrorCode,
    FailoverOfferEvent, HandoffMode, IsolationMode, MessageRole, NodeKind, NodeStatus,
    NoteDeliveryMode, PermissionMode, PushEvent, RpcError, Run, RunDeltaEvent,
    RunHandoffContinueParams, RunNode, RunShape, RunStartParams, RunStartResult, RunStatus,
    WorkflowDef, WorkflowNode,
};
use tokio::sync::{Mutex, mpsc, watch};

use crate::adapter::{AdapterRunRequest, AgentRegistry};
use crate::attention_bus::{AttentionBus, EventPublisher};
use crate::auto_routing::{
    current_slot_for_run, format_slot_label, from_gw_failure_kind, from_gw_slot,
    next_failover_candidate, resolve_auto_route, to_gw_binding,
};
use crate::context_spine::prepare_agent_context;
use crate::isolation::{
    SnapshotManifest, WorktreeLease, capture_snapshot, diff_workspace_against_manifest,
    prepare_isolated_slot,
};
use crate::mcp_hub::{McpHub, RunMcpRegistration};
use crate::protocol_bridge::BridgeAttentionContext;

#[derive(Debug, Clone)]
struct QueuedSupplementaryNote {
    note: String,
    agent_id: Option<String>,
    binding: Option<legato_protocol::AgentBinding>,
}

#[derive(Debug)]
pub struct RunEngine {
    store: Store,
    agents: Arc<AgentRegistry>,
    home_dir: PathBuf,
    socket_path: PathBuf,
    publisher: EventPublisher,
    attention: Arc<AttentionBus>,
    mcp_hub: Arc<McpHub>,
    active_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    pending_notes: Mutex<HashMap<String, Vec<QueuedSupplementaryNote>>>,
    run_permissions: Mutex<HashMap<String, PermissionMode>>,
}

impl RunEngine {
    #[must_use]
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        home_dir: PathBuf,
        socket_path: PathBuf,
        publisher: EventPublisher,
        attention: Arc<AttentionBus>,
        mcp_hub: Arc<McpHub>,
    ) -> Self {
        Self {
            store,
            agents,
            home_dir,
            socket_path,
            publisher,
            attention,
            mcp_hub,
            active_cancels: Mutex::new(HashMap::new()),
            pending_notes: Mutex::new(HashMap::new()),
            run_permissions: Mutex::new(HashMap::new()),
        }
    }

    async fn permission_mode_for_run(&self, run_id: &str, isolation: IsolationMode) -> PermissionMode {
        if isolation == IsolationMode::ReadOnly {
            return PermissionMode::ReadOnly;
        }
        self.run_permissions
            .lock()
            .await
            .get(run_id)
            .copied()
            .unwrap_or(PermissionMode::Ask)
    }

    /// Queue a supplementary user note that could not be carried inline in the protocol response.
    /// If the thread has no active run, dispatches immediately as the next user message; otherwise
    /// dispatches automatically as soon as the current run finishes.
    pub async fn enqueue_supplementary_note(
        self: &Arc<Self>,
        thread_id: &str,
        note: String,
        agent_id: Option<String>,
        binding: Option<legato_protocol::AgentBinding>,
    ) {
        let trimmed = note.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let thread_busy = self
            .store
            .get_thread(thread_id)
            .ok()
            .and_then(|t| t.active_run_id)
            .is_some();
        if thread_busy {
            self.pending_notes
                .lock()
                .await
                .entry(thread_id.to_owned())
                .or_default()
                .push(QueuedSupplementaryNote {
                    note: trimmed,
                    agent_id,
                    binding,
                });
        } else {
            self.dispatch_supplementary_note(thread_id.to_owned(), trimmed, agent_id, binding)
                .await;
        }
    }

    fn dispatch_supplementary_note(
        self: &Arc<Self>,
        thread_id: String,
        note: String,
        agent_id: Option<String>,
        binding: Option<legato_protocol::AgentBinding>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let engine = Arc::clone(self);
        Box::pin(async move {
            let agents = match agent_id {
                Some(aid) if !aid.trim().is_empty() => vec![AgentSelection {
                    agent_id: aid,
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Supplementary Note".to_owned()),
                    binding_override: binding,
                }],
                _ => Vec::new(),
            };
            let _ = engine
                .start_run(RunStartParams {
                    thread_id,
                    prompt: note,
                    shape: RunShape::Single,
                    agents,
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                })
                .await;
        })
    }

    async fn drain_queued_notes_for_thread(self: &Arc<Self>, thread_id: &str) {
        let queued = self.pending_notes.lock().await.remove(thread_id);
        let Some(notes) = queued else {
            return;
        };
        if notes.is_empty() {
            return;
        }
        let combined = notes
            .iter()
            .map(|n| n.note.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let last = notes.into_iter().last();
        let (agent_id, binding) = match last {
            Some(n) => (n.agent_id, n.binding),
            None => (None, None),
        };
        let fut = self.dispatch_supplementary_note(thread_id.to_owned(), combined, agent_id, binding);
        tokio::spawn(fut);
    }

    pub async fn active_run_count(&self) -> usize {
        self.active_cancels.lock().await.len()
    }

    pub fn emit(&self, event: PushEvent) {
        self.publisher.emit(event);
    }

    fn thread_context_meta(&self, thread_id: &str) -> (String, String, String) {
        if let Ok(thread) = self.store.get_thread(thread_id) {
            let ws_name = self
                .store
                .get_workspace(&thread.workspace_id)
                .map(|w| w.name)
                .unwrap_or_else(|_| thread.workspace_id.clone());
            (thread.workspace_id, ws_name, thread.title)
        } else {
            ("unknown".to_owned(), "Workspace".to_owned(), "Session".to_owned())
        }
    }

    /// Re-attach and resume a suspended DAG workflow gate after a daemon restart or hot upgrade
    /// (when the original in-memory task & `oneshot` waiter are no longer present).
    pub async fn resume_reattached_dag_gate(
        self: &Arc<Self>,
        run_id: &str,
        node_id: &str,
        approved: bool,
        note: Option<&str>,
    ) -> Result<(), RpcError> {
        let run = self.store.get_run(run_id).map_err(RpcError::from)?;
        let node = self.store.get_run_node(node_id).map_err(RpcError::from)?;
        if node.status != NodeStatus::WaitingApproval {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                format!("gate node {node_id} is no longer waiting_approval"),
            ));
        }

        let next_node_status = if approved {
            NodeStatus::Succeeded
        } else {
            NodeStatus::Skipped
        };
        let gate_output = match note.map(str::trim).filter(|s| !s.is_empty()) {
            Some(n) => format!("{} — Note: {n}", if approved { "Approved" } else { "Rejected" }),
            None => (if approved { "Approved" } else { "Rejected" }).to_owned(),
        };
        if let Ok(updated_node) = self.store.update_run_node(
            &node.id,
            next_node_status,
            Some(&gate_output),
            None,
            None,
            None,
            None,
        ) {
            self.emit(PushEvent::RunNodeUpdated(updated_node));
        }

        let all_nodes = self
            .store
            .list_run_nodes_for_run(&run.id)
            .map_err(RpcError::from)?;
        let thread = self
            .store
            .get_thread(&run.thread_id)
            .map_err(RpcError::from)?;
        let workspace = self
            .store
            .get_workspace(&thread.workspace_id)
            .map_err(RpcError::from)?;
        let cwd = PathBuf::from(&workspace.root_path);

        if let Ok(resumed_run) =
            self.store
                .update_run_status(&run.id, RunStatus::Running, None, None, None)
        {
            self.emit(PushEvent::RunUpdated(resumed_run));
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(run.id.clone(), cancel_tx);
        let eff_perm = if run.isolation_mode == IsolationMode::ReadOnly {
            PermissionMode::ReadOnly
        } else {
            PermissionMode::Ask
        };
        self.run_permissions
            .lock()
            .await
            .insert(run.id.clone(), eff_perm);

        let engine = Arc::clone(self);
        let run_clone = run.clone();
        let ws_label = workspace.name.clone();
        let ws_id = thread.workspace_id.clone();
        tokio::spawn(async move {
            let mut completed_keys: std::collections::HashSet<String> = all_nodes
                .iter()
                .filter(|n| matches!(n.status, NodeStatus::Succeeded | NodeStatus::Skipped))
                .map(|n| n.node_key.clone())
                .collect();
            let remaining: Vec<RunNode> = all_nodes
                .into_iter()
                .filter(|n| n.status == NodeStatus::Pending)
                .collect();

            let outcome = if !approved {
                for rem in remaining {
                    if let Ok(skipped) = engine.store.update_run_node(
                        &rem.id,
                        NodeStatus::Skipped,
                        None,
                        None,
                        None,
                        None,
                        None,
                    ) {
                        engine.emit(PushEvent::RunNodeUpdated(skipped));
                    }
                }
                Ok(format!("## {} (Gate)\n\nRejected by reviewer.", node.label))
            } else if remaining.is_empty() {
                Ok(format!("## {} (Gate)\n\nApproved.", node.label))
            } else {
                completed_keys.insert(node.node_key.clone());
                engine
                    .execute_dag_nodes_with_completed(
                        &run_clone,
                        &remaining,
                        completed_keys,
                        &cwd,
                        &ws_label,
                        &ws_id,
                        &[],
                        &[],
                        &HashMap::new(),
                        &HashMap::new(),
                        None,
                        cancel_rx.clone(),
                    )
                    .await
            };

            let (terminal_kind, terminal_output, terminal_error, final_run) = match outcome {
                Ok(summary) => {
                    if let Ok(msg) = engine.store.append_message(
                        &run_clone.thread_id,
                        Some(&run_clone.id),
                        None,
                        MessageRole::Assistant,
                        run_clone.primary_agent_id.as_deref(),
                        &summary,
                    ) {
                        engine.emit(PushEvent::MessageCreated(msg));
                    }
                    let res = engine.store.update_run_status(
                        &run_clone.id,
                        RunStatus::Succeeded,
                        Some(&summary),
                        None,
                        None,
                    );
                    (Some(AttentionKind::RunCompleted), summary, None, res)
                }
                Err(err) => {
                    let res = engine.store.update_run_status(
                        &run_clone.id,
                        RunStatus::Failed,
                        None,
                        Some("AGENT_EXECUTION_FAILED"),
                        Some(&err.detail),
                    );
                    (Some(AttentionKind::RunFailed), String::new(), Some(err.detail), res)
                }
            };
            if let Ok(updated) = final_run {
                engine.emit(PushEvent::RunUpdated(updated.clone()));
                if let Some(kind) = terminal_kind {
                    engine.raise_terminal_activity_and_summarize(
                        &updated,
                        kind,
                        updated.primary_agent_id.clone(),
                        None,
                        &cwd,
                        terminal_output,
                        Vec::new(),
                        terminal_error,
                    );
                }
            }
            if let Ok(t) = engine
                .store
                .set_thread_active_run(&run_clone.thread_id, None)
            {
                engine.emit(PushEvent::ThreadUpdated(t));
            }
            engine.active_cancels.lock().await.remove(&run_clone.id);
            engine.drain_queued_asks_for_thread(&run_clone.thread_id).await;
            engine.drain_queued_notes_for_thread(&run_clone.thread_id).await;
        });
        Ok(())
    }

    /// Cancel an active run if it is still running.
    pub async fn cancel_run(&self, run_id: &str) -> Result<RunStatus, RpcError> {
        let cancel_tx = self.active_cancels.lock().await.get(run_id).cloned();
        if let Some(tx) = cancel_tx {
            let _ = tx.send(true);
            let updated = self
                .store
                .update_run_status(run_id, RunStatus::Cancelled, None, None, None)
                .map_err(RpcError::from)?;
            self.emit(PushEvent::RunUpdated(updated.clone()));
            return Ok(updated.status);
        }
        let existing = self.store.get_run(run_id).map_err(RpcError::from)?;
        Ok(existing.status)
    }

    /// Wait up to `grace` for all running tasks to settle (used by `daemon.shutdown_for_upgrade`).
    pub async fn drain(&self, grace: Duration) -> usize {
        let initial = self.active_run_count().await;
        let deadline = tokio::time::Instant::now() + grace;
        while self.active_run_count().await > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        initial
    }

    /// Start a polymorphic Run (`single | discuss | compare | dag`) and stream real-time push events.
    pub async fn start_run(
        self: &Arc<Self>,
        params: RunStartParams,
    ) -> Result<RunStartResult, RpcError> {
        let thread = self
            .store
            .get_thread(&params.thread_id)
            .map_err(RpcError::from)?;
        let workspace = self
            .store
            .get_workspace(&thread.workspace_id)
            .map_err(RpcError::from)?;
        let cwd = PathBuf::from(&workspace.root_path);

        let parsed_dag = if params.shape == RunShape::Dag {
            let yaml = params.workflow_yaml.as_deref().ok_or_else(|| {
                RpcError::new(
                    ErrorCode::WorkflowInvalid,
                    "shape 'dag' requires workflow_yaml",
                )
            })?;
            let def = WorkflowDef::from_yaml(yaml)?;
            let validation = def.validate();
            if !validation.valid {
                let first_code = validation
                    .issues
                    .first()
                    .map_or(ErrorCode::WorkflowInvalid, |i| i.code);
                let detail = validation
                    .issues
                    .iter()
                    .map(|i| i.detail.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(RpcError::new(first_code, detail));
            }
            Some((def, validation.topological_order))
        } else {
            None
        };

        let selections =
            resolve_agent_selections(&self.agents, &params.agents, &params.prompt, params.isolation_mode);
        let primary_agent = selections.first().map(|s| s.agent_id.as_str());

        let user_msg = self
            .store
            .append_message(
                &thread.id,
                None,
                None,
                MessageRole::User,
                None,
                &params.prompt,
            )
            .map_err(RpcError::from)?;
        self.emit(PushEvent::MessageCreated(user_msg));

        let run = self
            .store
            .create_run(
                &thread.id,
                params.shape,
                params.isolation_mode,
                &params.prompt,
                primary_agent,
                params.workflow_def_id.as_deref(),
            )
            .map_err(RpcError::from)?;

        let updated_thread = self
            .store
            .set_thread_active_run(&thread.id, Some(&run.id))
            .map_err(RpcError::from)?;
        self.emit(PushEvent::ThreadUpdated(updated_thread));

        let nodes = self.materialize_nodes(&run, &params, &selections, parsed_dag.as_ref())?;
        self.emit(PushEvent::RunUpdated(run.clone()));
        for node in &nodes {
            self.emit(PushEvent::RunNodeUpdated(node.clone()));
        }

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(run.id.clone(), cancel_tx);
        let eff_perm = if run.isolation_mode == IsolationMode::ReadOnly {
            PermissionMode::ReadOnly
        } else {
            params.permission_mode.unwrap_or(PermissionMode::Ask)
        };
        self.run_permissions
            .lock()
            .await
            .insert(run.id.clone(), eff_perm);

        let engine = Arc::clone(self);
        let run_clone = run.clone();
        let nodes_clone = nodes.clone();
        let workspace_label = workspace.name.clone();
        let workspace_id = thread.workspace_id.clone();
        let references = params.references;
        let excluded_memory_ids = params.excluded_memory_ids;
        let reasoning_map: HashMap<String, Option<String>> = selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.reasoning_effort.clone()))
            .collect();
        let binding_map: HashMap<String, Option<AgentGatewayBinding>> = selections
            .iter()
            .map(|s| {
                (
                    s.agent_id.clone(),
                    s.binding_override.as_ref().map(to_gw_binding),
                )
            })
            .collect();

        tokio::spawn(async move {
            engine
                .execute_run_task(
                    run_clone,
                    nodes_clone,
                    cwd,
                    workspace_label,
                    workspace_id,
                    references,
                    excluded_memory_ids,
                    reasoning_map,
                    binding_map,
                    cancel_rx,
                )
                .await;
        });

        Ok(RunStartResult { run, nodes })
    }

    /// Execute a 1-click mid-write failover continuation from a previously failed run onto
    /// `params.target_slot`, preserving workspace diff and context via Live Context Spine.
    pub async fn handoff_continue(
        self: &Arc<Self>,
        params: RunHandoffContinueParams,
    ) -> Result<RunStartResult, RpcError> {
        let prev_run = self
            .store
            .get_run(&params.run_id)
            .map_err(RpcError::from)?;
        let continuation_prompt = format!(
            "Continue the previous task that was interrupted due to quota/rate limits. \
             Inspect any existing modifications in the current workspace diff and finish cleanly without duplicating completed work:\n\n{}",
            prev_run.prompt
        );
        self.start_run(RunStartParams {
            thread_id: prev_run.thread_id,
            prompt: continuation_prompt,
            shape: RunShape::Single,
            agents: vec![AgentSelection {
                agent_id: params.target_slot.agent_id,
                model: params.target_slot.model,
                reasoning_effort: None,
                role_tag: Some("Failover Continuation".to_owned()),
                binding_override: Some(params.target_slot.binding),
            }],
            isolation_mode: prev_run.isolation_mode,
            permission_mode: None,
            workflow_yaml: None,
            workflow_def_id: None,
            references: Vec::new(),
            excluded_memory_ids: Vec::new(),
        })
        .await
    }

    fn materialize_nodes(
        &self,
        run: &Run,
        params: &RunStartParams,
        selections: &[AgentSelection],
        parsed_dag: Option<&(WorkflowDef, Vec<String>)>,
    ) -> Result<Vec<RunNode>, RpcError> {
        let mut nodes = Vec::new();
        match run.shape {
            RunShape::Single => {
                let sel = &selections[0];
                let node = self
                    .store
                    .create_run_node(
                        &run.id,
                        "answer",
                        NodeKind::Agent,
                        &format!("Agent · {}", sel.agent_id),
                        Some(&sel.agent_id),
                        sel.model.as_deref(),
                        &[],
                        Some(&params.prompt),
                    )
                    .map_err(RpcError::from)?;
                nodes.push(node);
            }
            RunShape::Compare => {
                for (idx, sel) in selections.iter().enumerate() {
                    let key = format!("candidate_{}", idx + 1);
                    let role_suffix = sel
                        .role_tag
                        .as_deref()
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default();
                    let node = self
                        .store
                        .create_run_node(
                            &run.id,
                            &key,
                            NodeKind::Agent,
                            &format!("Candidate {} · {}{role_suffix}", idx + 1, sel.agent_id),
                            Some(&sel.agent_id),
                            sel.model.as_deref(),
                            &[],
                            Some(&params.prompt),
                        )
                        .map_err(RpcError::from)?;
                    nodes.push(node);
                }
            }
            RunShape::Discuss => {
                let mut perspective_keys = Vec::new();
                for (idx, sel) in selections.iter().enumerate() {
                    let key = format!("perspective_{}", idx + 1);
                    perspective_keys.push(key.clone());
                    let role_suffix = sel
                        .role_tag
                        .as_deref()
                        .map(|r| format!(" ({r})"))
                        .unwrap_or_default();
                    let node = self
                        .store
                        .create_run_node(
                            &run.id,
                            &key,
                            NodeKind::Agent,
                            &format!("Perspective {} · {}{role_suffix}", idx + 1, sel.agent_id),
                            Some(&sel.agent_id),
                            sel.model.as_deref(),
                            &[],
                            Some(&params.prompt),
                        )
                        .map_err(RpcError::from)?;
                    nodes.push(node);
                }
                let chair = &selections[0];
                let synth = self
                    .store
                    .create_run_node(
                        &run.id,
                        "synthesis",
                        NodeKind::Agent,
                        &format!("Synthesis · {}", chair.agent_id),
                        Some(&chair.agent_id),
                        chair.model.as_deref(),
                        &perspective_keys,
                        Some(&params.prompt),
                    )
                    .map_err(RpcError::from)?;
                nodes.push(synth);
            }
            RunShape::Dag => {
                if let Some((def, topo_order)) = parsed_dag {
                    let by_id: HashMap<&str, &WorkflowNode> =
                        def.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
                    for node_id in topo_order {
                        if let Some(wf_node) = by_id.get(node_id.as_str()) {
                            let label = wf_node.label.clone().unwrap_or_else(|| wf_node.id.clone());
                            let input_text = match wf_node.kind {
                                NodeKind::Agent => wf_node.prompt.as_deref(),
                                NodeKind::Command => wf_node.command.as_deref(),
                                NodeKind::Gate => wf_node.gate_prompt.as_deref(),
                            };
                            let node = self
                                .store
                                .create_run_node(
                                    &run.id,
                                    &wf_node.id,
                                    wf_node.kind,
                                    &label,
                                    wf_node.agent.as_deref(),
                                    wf_node.model.as_deref(),
                                    &wf_node.deps,
                                    input_text,
                                )
                                .map_err(RpcError::from)?;
                            nodes.push(node);
                        }
                    }
                }
            }
        }
        Ok(nodes)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_run_task(
        self: Arc<Self>,
        run: Run,
        nodes: Vec<RunNode>,
        cwd: PathBuf,
        workspace_label: String,
        workspace_id: String,
        references: Vec<EntityReference>,
        excluded_memory_ids: Vec<String>,
        reasoning_map: HashMap<String, Option<String>>,
        binding_map: HashMap<String, Option<AgentGatewayBinding>>,
        cancel_rx: watch::Receiver<bool>,
    ) {
        if let Ok(running) =
            self.store
                .update_run_status(&run.id, RunStatus::Running, None, None, None)
        {
            self.emit(PushEvent::RunUpdated(running));
        }

        // Prepare isolation workspace (WorktreeCoW or DirectSnapshot) + pre-run atomic snapshot.
        let (exec_cwd, worktree_lease, pre_snapshot): (
            PathBuf,
            Option<WorktreeLease>,
            Option<SnapshotManifest>,
        ) = self.prepare_execution_workspace(&run, &cwd).await;

        let outcome: Result<String, RpcError> = match run.shape {
            RunShape::Single => {
                if let Some(node) = nodes.first() {
                    self.execute_agent_node(
                        &run,
                        node,
                        &exec_cwd,
                        &workspace_id,
                        &references,
                        &excluded_memory_ids,
                        &reasoning_map,
                        &binding_map,
                        pre_snapshot.as_ref(),
                        "Primary Answer",
                        cancel_rx.clone(),
                    )
                    .await
                } else {
                    Err(RpcError::new(
                        ErrorCode::InternalError,
                        "single run missing node",
                    ))
                }
            }
            RunShape::Compare => {
                self.execute_parallel_nodes(
                    &run,
                    &nodes,
                    &exec_cwd,
                    &workspace_id,
                    &references,
                    &excluded_memory_ids,
                    &reasoning_map,
                    &binding_map,
                    pre_snapshot.as_ref(),
                    cancel_rx.clone(),
                )
                .await
            }
            RunShape::Discuss => {
                self.execute_discuss_run(
                    &run,
                    &nodes,
                    &exec_cwd,
                    &workspace_id,
                    &references,
                    &excluded_memory_ids,
                    &reasoning_map,
                    &binding_map,
                    pre_snapshot.as_ref(),
                    cancel_rx.clone(),
                )
                .await
            }
            RunShape::Dag => {
                self.execute_dag_nodes(
                    &run,
                    &nodes,
                    &exec_cwd,
                    &workspace_label,
                    &workspace_id,
                    &references,
                    &excluded_memory_ids,
                    &reasoning_map,
                    &binding_map,
                    pre_snapshot.as_ref(),
                    cancel_rx.clone(),
                )
                .await
            }
        };

        // Capture post-run Patch if workspace files changed relative to pre-run snapshot.
        let mut changed_files_summary: Vec<String> = Vec::new();
        if let Some(before) = pre_snapshot
            && let Ok(computed) = diff_workspace_against_manifest(&self.store, &exec_cwd, &before)
            && !computed.files_changed.is_empty()
        {
            changed_files_summary = computed
                .files_changed
                .iter()
                .map(|f| format!("{} (+{} / -{})", f.path, f.additions, f.deletions))
                .collect();
            let title: String = run.prompt.chars().take(60).collect();
            let summary = format!("{} file(s) changed", computed.files_changed.len());
            let base_ref = worktree_lease.as_ref().and_then(|l| l.base_ref.as_deref());
            let wt_str = worktree_lease
                .as_ref()
                .map(|l| l.worktree_path.display().to_string());
            if let Ok(patch) = self.store.create_patch(
                &run.id,
                nodes.last().map(|n| n.id.as_str()),
                &run.thread_id,
                &title,
                &summary,
                base_ref,
                None,
                wt_str.as_deref(),
                &computed.diff_text,
                &computed.files_changed,
            ) {
                self.emit(PushEvent::PatchUpdated(patch));
            }
        }

        let mut terminal_kind: Option<AttentionKind> = None;
        let mut terminal_output = String::new();
        let mut terminal_error: Option<String> = None;

        let final_run = match outcome {
            Ok(summary) => {
                let status = if *cancel_rx.borrow() {
                    RunStatus::Cancelled
                } else {
                    RunStatus::Succeeded
                };
                if status == RunStatus::Succeeded {
                    terminal_kind = Some(AttentionKind::RunCompleted);
                    terminal_output = summary.clone();
                    if let Ok(msg) = self.store.append_message(
                        &run.thread_id,
                        Some(&run.id),
                        None,
                        MessageRole::Assistant,
                        run.primary_agent_id.as_deref(),
                        &summary,
                    ) {
                        self.emit(PushEvent::MessageCreated(msg));
                    }
                }
                self.store
                    .update_run_status(&run.id, status, Some(&summary), None, None)
            }
            Err(err) => {
                terminal_kind = Some(AttentionKind::RunFailed);
                terminal_error = Some(err.detail.clone());
                let code_str = serde_json::to_string(&err.code)
                    .unwrap_or_else(|_| "\"INTERNAL_ERROR\"".to_owned());
                let code_clean = code_str.trim_matches('"');
                self.store.update_run_status(
                    &run.id,
                    RunStatus::Failed,
                    None,
                    Some(code_clean),
                    Some(&err.detail),
                )
            }
        };

        if let Ok(updated) = final_run {
            self.emit(PushEvent::RunUpdated(updated.clone()));
            // Raise CandidatePick blocking item when a Compare run completes with >= 2 candidates.
            if updated.shape == RunShape::Compare && updated.status == RunStatus::Succeeded {
                self.raise_compare_candidate_pick(&updated);
            }
            // Raise RunCompleted / RunFailed activity item and kick off hidden model summary.
            if let Some(kind) = terminal_kind {
                let primary_agent = updated
                    .primary_agent_id
                    .clone()
                    .or_else(|| nodes.first().and_then(|n| n.agent_id.clone()));
                let primary_binding = primary_agent
                    .as_deref()
                    .and_then(|aid| binding_map.get(aid).cloned().flatten());
                self.raise_terminal_activity_and_summarize(
                    &updated,
                    kind,
                    primary_agent,
                    primary_binding,
                    &cwd,
                    terminal_output,
                    changed_files_summary,
                    terminal_error,
                );
            }
        }
        if let Ok(thread) = self.store.set_thread_active_run(&run.thread_id, None) {
            self.emit(PushEvent::ThreadUpdated(thread));
        }
        self.active_cancels.lock().await.remove(&run.id);
        self.run_permissions.lock().await.remove(&run.id);

        // Drain any queued follow-up asks and supplementary notes now that the primary run has settled.
        self.drain_queued_asks_for_thread(&run.thread_id).await;
        self.drain_queued_notes_for_thread(&run.thread_id).await;
    }

    async fn prepare_execution_workspace(
        &self,
        run: &Run,
        cwd: &Path,
    ) -> (PathBuf, Option<WorktreeLease>, Option<SnapshotManifest>) {
        if !cwd.is_dir() || run.isolation_mode == IsolationMode::ReadOnly {
            return (cwd.to_path_buf(), None, None);
        }

        let store = self.store.clone();
        let home = self.home_dir.clone();
        let root = cwd.to_path_buf();
        let run_id = run.id.clone();
        let thread_id = run.thread_id.clone();
        let isolation = run.isolation_mode;

        tokio::task::spawn_blocking(move || {
            let mut lease = None;
            let exec_dir = if isolation == IsolationMode::WorktreeCow {
                match prepare_isolated_slot(&home, &root, &run_id) {
                    Ok(wt) => {
                        let p = wt.worktree_path.clone();
                        lease = Some(wt);
                        p
                    }
                    Err(_) => root.clone(),
                }
            } else {
                root.clone()
            };

            let manifest =
                match capture_snapshot(&store, &exec_dir, &thread_id, Some(&run_id), "pre_run") {
                    Ok((snap_id, manifest)) => {
                        let _ = store.update_run_base_snapshot(&run_id, &snap_id);
                        Some(manifest)
                    }
                    Err(_) => None,
                };
            (exec_dir, lease, manifest)
        })
        .await
        .unwrap_or_else(|_| (cwd.to_path_buf(), None, None))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_parallel_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        workspace_id: &str,
        references: &[EntityReference],
        excluded_memory_ids: &[String],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let isolate_each = run.shape == RunShape::Compare
            && run.isolation_mode == IsolationMode::WorktreeCow
            && cwd.is_dir();

        let mut handles = Vec::with_capacity(nodes.len());
        for node in nodes {
            let engine = Arc::clone(self);
            let run_c = run.clone();
            let node_c = node.clone();
            let cwd_c = cwd.to_path_buf();
            let ws_c = workspace_id.to_owned();
            let refs_c = references.to_vec();
            let excl_c = excluded_memory_ids.to_vec();
            let reason_c = reasoning_map.clone();
            let bind_c = binding_map.clone();
            let shared_snap = pre_snapshot.cloned();
            let cancel_c = cancel_rx.clone();
            handles.push(tokio::spawn(async move {
                let mut exec_dir = cwd_c.clone();
                let mut slot_lease = None;
                let mut before_manifest = None;

                if isolate_each {
                    let slot_id = format!("{}_{}", run_c.id, node_c.node_key);
                    let home = engine.home_dir.clone();
                    let root = cwd_c.clone();
                    let store = engine.store.clone();
                    let thread_id = run_c.thread_id.clone();
                    let run_id = run_c.id.clone();
                    let prepared = tokio::task::spawn_blocking(move || {
                        let lease = prepare_isolated_slot(&home, &root, &slot_id).ok()?;
                        let (_snap, manifest) = capture_snapshot(
                            &store,
                            &lease.worktree_path,
                            &thread_id,
                            Some(&run_id),
                            "pre_candidate",
                        )
                        .ok()?;
                        Some((lease, manifest))
                    })
                    .await
                    .ok()
                    .flatten();

                    if let Some((lease, manifest)) = prepared {
                        exec_dir = lease.worktree_path.clone();
                        if let Ok(updated_node) = engine
                            .store
                            .update_run_node_worktree(&node_c.id, &exec_dir.display().to_string())
                        {
                            engine.emit(PushEvent::RunNodeUpdated(updated_node));
                        }
                        slot_lease = Some(lease);
                        before_manifest = Some(manifest);
                    }
                }

                let eff_snap = before_manifest.as_ref().or(shared_snap.as_ref());
                let output = engine
                    .execute_agent_node(
                        &run_c,
                        &node_c,
                        &exec_dir,
                        &ws_c,
                        &refs_c,
                        &excl_c,
                        &reason_c,
                        &bind_c,
                        eff_snap,
                        &node_c.label,
                        cancel_c,
                    )
                    .await?;

                // Persist per-candidate Patch if this candidate modified files in its isolated slot.
                if let Some(before) = before_manifest
                    && let Ok(computed) =
                        diff_workspace_against_manifest(&engine.store, &exec_dir, &before)
                    && !computed.files_changed.is_empty()
                {
                    let wt_str = slot_lease
                        .as_ref()
                        .map(|l| l.worktree_path.display().to_string());
                    let base_ref = slot_lease.as_ref().and_then(|l| l.base_ref.as_deref());
                    let summary = format!(
                        "{} · {} file(s) changed",
                        node_c.label,
                        computed.files_changed.len()
                    );
                    if let Ok(patch) = engine.store.create_patch(
                        &run_c.id,
                        Some(&node_c.id),
                        &run_c.thread_id,
                        &node_c.label,
                        &summary,
                        base_ref,
                        None,
                        wt_str.as_deref(),
                        &computed.diff_text,
                        &computed.files_changed,
                    ) {
                        engine.emit(PushEvent::PatchUpdated(patch));
                    }
                }

                Ok::<_, RpcError>(output)
            }));
        }

        let mut sections = Vec::new();
        for handle in handles {
            let text = handle
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
            sections.push(text);
        }
        Ok(sections.join("\n---\n\n"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_discuss_run(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        workspace_id: &str,
        references: &[EntityReference],
        excluded_memory_ids: &[String],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let (perspectives, synth_opt) = match nodes.split_last() {
            Some((last, rest)) if last.node_key == "synthesis" => (rest, Some(last)),
            _ => (nodes, None),
        };

        let round_one = self
            .execute_parallel_nodes(
                run,
                perspectives,
                cwd,
                workspace_id,
                references,
                excluded_memory_ids,
                reasoning_map,
                binding_map,
                pre_snapshot,
                cancel_rx.clone(),
            )
            .await?;

        if let Some(synth) = synth_opt {
            let mut synth_node = synth.clone();
            synth_node.input_text = Some(format!(
                "Synthesize the following team perspectives into one unified recommendation:\n\n{round_one}"
            ));
            self.execute_agent_node(
                run,
                &synth_node,
                cwd,
                workspace_id,
                references,
                excluded_memory_ids,
                reasoning_map,
                binding_map,
                pre_snapshot,
                "Cross-Discussion Synthesis",
                cancel_rx,
            )
            .await
        } else {
            Ok(round_one)
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_dag_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        workspace_label: &str,
        workspace_id: &str,
        references: &[EntityReference],
        excluded_memory_ids: &[String],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        self.execute_dag_nodes_with_completed(
            run,
            nodes,
            std::collections::HashSet::new(),
            cwd,
            workspace_label,
            workspace_id,
            references,
            excluded_memory_ids,
            reasoning_map,
            binding_map,
            pre_snapshot,
            cancel_rx,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_dag_nodes_with_completed(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        mut completed: std::collections::HashSet<String>,
        cwd: &Path,
        workspace_label: &str,
        workspace_id: &str,
        references: &[EntityReference],
        excluded_memory_ids: &[String],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let mut outputs: Vec<String> = Vec::new();
        let mut remaining: Vec<RunNode> = nodes.to_vec();
        let mut rejected_gate = false;

        while !remaining.is_empty() {
            if *cancel_rx.borrow() || rejected_gate {
                for node in remaining.drain(..) {
                    if let Ok(skipped) = self.store.update_run_node(
                        &node.id,
                        NodeStatus::Skipped,
                        None,
                        None,
                        None,
                        None,
                        None,
                    ) {
                        self.emit(PushEvent::RunNodeUpdated(skipped));
                    }
                }
                break;
            }

            // Select all nodes whose dependencies are satisfied — execute this layer in parallel!
            let (ready, pending): (Vec<RunNode>, Vec<RunNode>) = remaining
                .into_iter()
                .partition(|n| n.deps.iter().all(|d| completed.contains(d)));
            remaining = pending;

            if ready.is_empty() {
                return Err(RpcError::new(
                    ErrorCode::WorkflowCycleDetected,
                    "DAG execution stalled on unresolved dependencies",
                ));
            }

            let mut handles = Vec::with_capacity(ready.len());
            for node in ready {
                let engine = Arc::clone(self);
                let run_c = run.clone();
                let cwd_c = cwd.to_path_buf();
                let ws_label = workspace_label.to_owned();
                let ws_c = workspace_id.to_owned();
                let refs_c = references.to_vec();
                let excl_c = excluded_memory_ids.to_vec();
                let reason_c = reasoning_map.clone();
                let bind_c = binding_map.clone();
                let snap_c = pre_snapshot.cloned();
                let cancel_c = cancel_rx.clone();

                handles.push(tokio::spawn(async move {
                    let key = node.node_key.clone();
                    match node.kind {
                        NodeKind::Agent => {
                            let out = engine
                                .execute_agent_node(
                                    &run_c,
                                    &node,
                                    &cwd_c,
                                    &ws_c,
                                    &refs_c,
                                    &excl_c,
                                    &reason_c,
                                    &bind_c,
                                    snap_c.as_ref(),
                                    &node.label,
                                    cancel_c,
                                )
                                .await?;
                            Ok::<_, RpcError>((key, format!("## {}\n\n{out}", node.label), false))
                        }
                        NodeKind::Command => {
                            let out = engine.execute_command_node(&run_c, &node, &cwd_c).await?;
                            Ok((
                                key,
                                format!("## {} (Command)\n\n```\n{out}\n```", node.label),
                                false,
                            ))
                        }
                        NodeKind::Gate => {
                            let approved = engine
                                .execute_gate_node(&run_c, &node, &ws_label, cancel_c)
                                .await?;
                            if approved {
                                Ok((key, format!("## {} (Gate)\n\nApproved.", node.label), false))
                            } else {
                                Ok((
                                    key,
                                    format!("## {} (Gate)\n\nRejected by reviewer.", node.label),
                                    true,
                                ))
                            }
                        }
                    }
                }));
            }

            for handle in handles {
                let (key, section, gate_rejected) = handle
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                completed.insert(key);
                outputs.push(section);
                if gate_rejected {
                    rejected_gate = true;
                }
            }
        }

        Ok(outputs.join("\n\n"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_agent_node(
        &self,
        run: &Run,
        node: &RunNode,
        cwd: &Path,
        workspace_id: &str,
        references: &[EntityReference],
        excluded_memory_ids: &[String],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        role_label: &str,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        const MAX_FAILOVER_ATTEMPTS: usize = 4;

        let initial_agent_id = node.agent_id.as_deref().unwrap_or("legato-demo");
        let initial_override = binding_map.get(initial_agent_id).cloned().flatten();
        let mut current_slot = current_slot_for_run(
            &self.agents,
            initial_agent_id,
            initial_override.as_ref(),
            node.model.as_deref(),
        );
        let mut tried_keys: Vec<String> = Vec::new();
        let mut failover_banner: Option<(String, String)> = None;
        let mut carry_over_mcp_grants = None;

        if let Ok(running) =
            self.store
                .update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)
        {
            self.emit(PushEvent::RunNodeUpdated(running));
        }

        for _attempt in 0..MAX_FAILOVER_ATTEMPTS {
            let slot_key = current_slot.cooldown_key();
            tried_keys.push(slot_key.clone());
            let agent_id = current_slot.agent_id.clone();

            // Live Context Spine: decide HotResume vs CrossAgentPacket vs Fresh and push receipt.
            let effective_prompt = node.input_text.as_deref().unwrap_or(&run.prompt);
            let mut prepared = prepare_agent_context(
                &self.store,
                &run.id,
                &run.thread_id,
                workspace_id,
                &agent_id,
                Some(&slot_key),
                cwd,
                effective_prompt,
                references,
                excluded_memory_ids,
            )?;
            let prepared_memory_rev = prepared.injected_memory_rev;
            let effective_resume_sid = prepared.resume_session_id.clone();
            if let Some((from_label, summary_line)) = failover_banner.take() {
                prepared.receipt.mode = HandoffMode::CrossAgentPacket;
                prepared.receipt.from_agent_id = Some(from_label.clone());
                prepared.receipt.summary_preview = summary_line.clone();
                let mut ctx = format!(
                    "# Legato Automatic Cross-Subscription Failover\n\
                     {summary_line}\n\
                     Continue cleanly from the active context and workspace state below.\n\n"
                );
                if let Some(prev_ctx) = prepared.system_context.take() {
                    ctx.push_str(&prev_ctx);
                }
                prepared.system_context = Some(ctx);
                prepared.resume_session_id = None;
            }
            if let Ok(payload) = serde_json::to_string(&prepared.receipt) {
                let _ = self.store.append_event(
                    &run.id,
                    Some(&node.id),
                    &run.thread_id,
                    "handoff_prepared",
                    &payload,
                );
            }
            self.emit(PushEvent::HandoffPrepared(prepared.receipt));

            let adapter_res = self
                .agents
                .resolve_for_binding(&agent_id, Some(&current_slot.binding));

            let result = match adapter_res {
                Ok(adapter) => {
                    let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<String>();
                    let publisher = self.publisher.clone();
                    let run_id = run.id.clone();
                    let node_id = node.id.clone();
                    let thread_id = run.thread_id.clone();
                    let agent_id_opt = Some(agent_id.clone());

                    let forwarder = tokio::spawn(async move {
                        while let Some(chunk) = chunk_rx.recv().await {
                            publisher.emit(PushEvent::RunDelta(RunDeltaEvent {
                                run_id: run_id.clone(),
                                node_id: node_id.clone(),
                                thread_id: thread_id.clone(),
                                agent_id: agent_id_opt.clone(),
                                chunk,
                                done: false,
                            }));
                        }
                    });

                    let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
                    let perm_mode = self
                        .permission_mode_for_run(&run.id, run.isolation_mode)
                        .await;
                    let slot_label = current_slot.label.clone().unwrap_or_else(|| {
                        format_slot_label(&self.agents, &agent_id, &current_slot.binding)
                    });
                    let (gw_target_id, gw_model) = match &current_slot.binding {
                        AgentGatewayBinding::LegatoGateway {
                            target_id,
                            default_model,
                        } => (
                            Some(target_id.clone()),
                            current_slot.model.clone().or_else(|| default_model.clone()),
                        ),
                        AgentGatewayBinding::NativeOfficial => (None, current_slot.model.clone()),
                    };
                    let mcp_inj = self
                        .mcp_hub
                        .prepare_run_injection(RunMcpRegistration {
                            workspace_id: ws_id.clone(),
                            workspace_name: ws_name.clone(),
                            workspace_root: cwd.to_path_buf(),
                            thread_id: run.thread_id.clone(),
                            thread_title: thr_title.clone(),
                            run_id: run.id.clone(),
                            node_id: node.id.clone(),
                            agent_id: agent_id.clone(),
                            slot_key: Some(slot_key.clone()),
                            slot_label: Some(slot_label.clone()),
                            original_input: run.prompt.clone(),
                            gateway_target_id: gw_target_id,
                            gateway_model: gw_model,
                            socket_path: self.socket_path.clone(),
                            hub_binary_override: None,
                            user_home_override: None,
                            carry_over_grants: carry_over_mcp_grants.clone(),
                        })
                        .await;
                    carry_over_mcp_grants = self.mcp_hub.grants_for_run(&mcp_inj.run_token).await;
                    let run_mcp_token = mcp_inj.run_token.clone();

                    // Append progressive Skill disclosure summary (names + 1-line descriptions ONLY)
                    // onto system context; full SKILL.md bodies are fetched on demand via `skill_read`.
                    let effective_system_context = match (
                        prepared.system_context,
                        mcp_inj.skill_prompt_section.as_deref(),
                    ) {
                        (Some(base), Some(skill_sec)) if !base.trim().is_empty() => {
                            Some(format!("{base}\n\n{skill_sec}"))
                        }
                        (_, Some(skill_sec)) => Some(skill_sec.to_owned()),
                        (base, None) => base,
                    };

                    let req = AdapterRunRequest {
                        agent_id: agent_id.clone(),
                        model: current_slot.model.clone().or_else(|| node.model.clone()),
                        reasoning_effort: reasoning_map.get(&agent_id).cloned().flatten(),
                        prompt: node
                            .input_text
                            .clone()
                            .unwrap_or_else(|| run.prompt.clone()),
                        system_context: effective_system_context,
                        resume_session_id: prepared.resume_session_id,
                        isolation_mode: run.isolation_mode,
                        cwd: cwd.to_path_buf(),
                        role_label: role_label.to_owned(),
                        binding_override: Some(current_slot.binding.clone()),
                        attention_ctx: Some(BridgeAttentionContext {
                            attention: Arc::clone(&self.attention),
                            workspace_id: ws_id,
                            workspace_name: ws_name,
                            thread_id: run.thread_id.clone(),
                            thread_title: thr_title,
                            run_id: run.id.clone(),
                            node_id: node.id.clone(),
                            agent_id: agent_id.clone(),
                            slot_key: Some(slot_key.clone()),
                            slot_label: Some(slot_label),
                            original_input: run.prompt.clone(),
                            permission_mode: perm_mode,
                            cancel_rx: cancel_rx.clone(),
                        }),
                        mcp_injection: Some(mcp_inj),
                    };

                    let run_res = adapter.run_streaming(req, chunk_tx).await;
                    self.mcp_hub.release_run_session(&run_mcp_token).await;
                    let _ = forwarder.await;

                    self.emit(PushEvent::RunDelta(RunDeltaEvent {
                        run_id: run.id.clone(),
                        node_id: node.id.clone(),
                        thread_id: run.thread_id.clone(),
                        agent_id: Some(agent_id.clone()),
                        chunk: String::new(),
                        done: true,
                    }));

                    run_res
                }
                Err(err) => Err(err),
            };

            if *cancel_rx.borrow() {
                if let Ok(cancelled) = self.store.update_run_node(
                    &node.id,
                    NodeStatus::Cancelled,
                    None,
                    None,
                    None,
                    None,
                    None,
                ) {
                    self.emit(PushEvent::RunNodeUpdated(cancelled));
                }
                return Ok(String::new());
            }

            match result {
                Ok(out) => {
                    if let Some(gw) = self.agents.gateway() {
                        gw.slot_cooldowns.record_success(&slot_key);
                    }
                    // Persist native CLI session binding tagged with exact slot_key and last_injected_memory_rev
                    // so HotResume detects memory changes accurately and cross-source switches never reuse incompatible sessions.
                    if let Some(native_sid) = out
                        .native_session_id
                        .as_deref()
                        .or(effective_resume_sid.as_deref())
                    {
                        let meta_json = serde_json::json!({
                            "slot_key": slot_key,
                            "last_injected_memory_rev": prepared_memory_rev,
                        })
                        .to_string();
                        let _ = self.store.upsert_native_binding(
                            &run.thread_id,
                            &agent_id,
                            native_sid,
                            &cwd.display().to_string(),
                            &meta_json,
                        );
                    }
                    if let Ok(done_node) = self.store.update_run_node(
                        &node.id,
                        NodeStatus::Succeeded,
                        Some(&out.full_text),
                        Some(0),
                        Some(out.tokens_in),
                        Some(out.tokens_out),
                        None,
                    ) {
                        self.emit(PushEvent::RunNodeUpdated(done_node));
                    }
                    return Ok(out.full_text);
                }
                Err(err) => {
                    let failure_kind = classify_cli_failure(&err.detail);
                    if failure_kind.is_failover_eligible()
                        && let Some(gw) = self.agents.gateway()
                    {
                        gw.slot_cooldowns
                            .record_failure(&slot_key, failure_kind, &err.detail);

                        if let Some(next_slot) = next_failover_candidate(&self.agents, &tried_keys)
                        {
                            let changed_files_count = if run.isolation_mode
                                == IsolationMode::ReadOnly
                            {
                                0
                            } else if let Some(before) = pre_snapshot {
                                diff_workspace_against_manifest(&self.store, cwd, before)
                                    .map(|d| d.files_changed.len())
                                    .unwrap_or(0)
                            } else {
                                0
                            };

                            let policy = gw.vault.get_auto_routing().failover_policy;
                            let auto_proceed = match policy {
                                GwFailoverPolicyMode::AlwaysAuto => true,
                                GwFailoverPolicyMode::SmartTiered => changed_files_count == 0,
                                GwFailoverPolicyMode::ManualOnly => false,
                            };

                            let from_label = current_slot.label.clone().unwrap_or_else(|| {
                                format_slot_label(
                                    &self.agents,
                                    &current_slot.agent_id,
                                    &current_slot.binding,
                                )
                            });
                            let to_label = next_slot.label.clone().unwrap_or_else(|| {
                                format_slot_label(
                                    &self.agents,
                                    &next_slot.agent_id,
                                    &next_slot.binding,
                                )
                            });

                            if auto_proceed {
                                let summary = format!(
                                    "自动接力：{from_label} 触发限额/异常 → {to_label}"
                                );
                                let (ws_id, ws_name, thr_title) =
                                    self.thread_context_meta(&run.thread_id);
                                let _ = self.attention.raise(NewAttentionItem {
                                    kind: AttentionKind::HandoffDone,
                                    workspace_id: ws_id,
                                    workspace_name: ws_name,
                                    thread_id: run.thread_id.clone(),
                                    thread_title: thr_title,
                                    run_id: Some(run.id.clone()),
                                    node_id: Some(node.id.clone()),
                                    agent_id: Some(next_slot.agent_id.clone()),
                                    slot_key: Some(next_slot.cooldown_key()),
                                    slot_label: Some(to_label.clone()),
                                    group_key: Some(run.id.clone()),
                                    title: format!("{from_label} 受限，已交给 {to_label} 继续"),
                                    question: summary.clone(),
                                    consequence: String::new(),
                                    evidence_json: serde_json::json!({
                                        "from_slot": from_label,
                                        "to_slot": to_label,
                                        "failure_kind": from_gw_failure_kind(failure_kind),
                                        "error": err.detail,
                                    })
                                    .to_string(),
                                    options: Vec::new(),
                                    original_input: run.prompt.clone(),
                                    summary: None,
                                    summary_state: AttentionSummaryState::None,
                                    resolver_ref: None,
                                });
                                failover_banner = Some((from_label, summary));
                                current_slot = next_slot;
                                continue;
                            }

                            // SmartTiered mid-write (changed_files_count > 0) or ManualOnly:
                            // Do NOT blindly mix edits — emit FailoverOffered AND raise a unified
                            // `failover_offer` item in AttentionBus so Inbox and banner stay synced!
                            let offer = FailoverOfferEvent {
                                run_id: run.id.clone(),
                                node_id: node.id.clone(),
                                thread_id: run.thread_id.clone(),
                                from_slot: from_gw_slot(&current_slot),
                                suggested_slot: from_gw_slot(&next_slot),
                                failure_kind: from_gw_failure_kind(failure_kind),
                                reason: err.detail.clone(),
                                changed_files_count,
                                prompt: node
                                    .input_text
                                    .clone()
                                    .unwrap_or_else(|| run.prompt.clone()),
                                created_at: chrono::Utc::now().timestamp_millis(),
                            };
                            let offer_json = serde_json::to_string(&offer).unwrap_or_else(|_| "{}".to_owned());
                            let _ = self.store.append_event(
                                &run.id,
                                Some(&node.id),
                                &run.thread_id,
                                "failover_offered",
                                &offer_json,
                            );
                            let (ws_id, ws_name, thr_title) =
                                self.thread_context_meta(&run.thread_id);
                            let _ = self.attention.raise(NewAttentionItem {
                                kind: AttentionKind::FailoverOffer,
                                workspace_id: ws_id,
                                workspace_name: ws_name,
                                thread_id: run.thread_id.clone(),
                                thread_title: thr_title,
                                run_id: Some(run.id.clone()),
                                node_id: Some(node.id.clone()),
                                agent_id: Some(current_slot.agent_id.clone()),
                                slot_key: Some(current_slot.cooldown_key()),
                                slot_label: Some(from_label.clone()),
                                group_key: Some(run.id.clone()),
                                title: format!("{from_label} 受限，是否由 {to_label} 接力继续？"),
                                question: format!(
                                    "当前工作区已有 {changed_files_count} 个文件改动。确认后将携带 Context Spine 与当前 Diff 交给 {to_label} 继续完成。"
                                ),
                                consequence: format!(
                                    "将以 {to_label} 发起新原生会话并接着处理未完成的改动。"
                                ),
                                evidence_json: offer_json,
                                options: vec![
                                    AttentionOption {
                                        id: "accept_failover".to_owned(),
                                        label: format!("由 {to_label} 带 Diff 接力继续"),
                                        description: Some("保留当前改动并交接上下文".to_owned()),
                                        action: Some("accept_failover".to_owned()),
                                        high_impact: true,
                                    },
                                    AttentionOption {
                                        id: "decline_failover".to_owned(),
                                        label: "暂不接力".to_owned(),
                                        description: Some("保持当前状态由你手动处理".to_owned()),
                                        action: Some("decline_failover".to_owned()),
                                        high_impact: false,
                                    },
                                ],
                                original_input: run.prompt.clone(),
                                summary: None,
                                summary_state: AttentionSummaryState::None,
                                resolver_ref: Some(run.id.clone()),
                            });
                            self.emit(PushEvent::FailoverOffered(offer));
                        }
                    }

                    if let Ok(failed_node) = self.store.update_run_node(
                        &node.id,
                        NodeStatus::Failed,
                        None,
                        Some(1),
                        None,
                        None,
                        Some("AGENT_EXECUTION_FAILED"),
                    ) {
                        self.emit(PushEvent::RunNodeUpdated(failed_node));
                    }
                    return Err(err);
                }
            }
        }

        Err(RpcError::new(
            ErrorCode::AgentExecutionFailed,
            "all failover slots exhausted",
        ))
    }

    async fn execute_command_node(
        &self,
        run: &Run,
        node: &RunNode,
        cwd: &Path,
    ) -> Result<String, RpcError> {
        let cmd_str = node.input_text.as_deref().unwrap_or("").trim();
        if cmd_str.is_empty() {
            return Err(RpcError::new(
                ErrorCode::WorkflowInvalid,
                "command node has empty command",
            ));
        }

        if let Ok(running) =
            self.store
                .update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)
        {
            self.emit(PushEvent::RunNodeUpdated(running));
        }

        let cmd_owned = cmd_str.to_owned();
        let run_dir = if cwd.is_dir() {
            cwd.to_path_buf()
        } else {
            PathBuf::from(".")
        };
        let output = tokio::time::timeout(
            Duration::from_secs(60),
            tokio::task::spawn_blocking(move || {
                std::process::Command::new("sh")
                    .arg("-c")
                    .arg(cmd_owned)
                    .current_dir(run_dir)
                    .output()
            }),
        )
        .await
        .map_err(|_| RpcError::new(ErrorCode::AgentExecutionFailed, "command node timed out"))?
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
        .map_err(|err| RpcError::new(ErrorCode::IoError, err.to_string()))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = if stderr.is_empty() {
            stdout.into_owned()
        } else {
            format!("{stdout}\n{stderr}")
        };
        let exit_code = output.status.code().unwrap_or(-1);

        self.emit(PushEvent::RunDelta(RunDeltaEvent {
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            thread_id: run.thread_id.clone(),
            agent_id: None,
            chunk: combined.clone(),
            done: true,
        }));

        if output.status.success() {
            if let Ok(done_node) = self.store.update_run_node(
                &node.id,
                NodeStatus::Succeeded,
                Some(&combined),
                Some(exit_code),
                None,
                None,
                None,
            ) {
                self.emit(PushEvent::RunNodeUpdated(done_node));
            }
            Ok(combined)
        } else {
            if let Ok(failed_node) = self.store.update_run_node(
                &node.id,
                NodeStatus::Failed,
                Some(&combined),
                Some(exit_code),
                None,
                None,
                Some("AGENT_EXECUTION_FAILED"),
            ) {
                self.emit(PushEvent::RunNodeUpdated(failed_node));
            }
            Err(RpcError::new(
                ErrorCode::AgentExecutionFailed,
                format!("command exited with status {exit_code}"),
            ))
        }
    }

    async fn execute_gate_node(
        &self,
        run: &Run,
        node: &RunNode,
        workspace_label: &str,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<bool, RpcError> {
        let prompt = node
            .input_text
            .as_deref()
            .unwrap_or("Review workflow progress before continuing");
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        let effective_ws_name = if workspace_label.is_empty() {
            ws_name
        } else {
            workspace_label.to_owned()
        };

        if let Ok(waiting_node) = self.store.update_run_node(
            &node.id,
            NodeStatus::WaitingApproval,
            Some(prompt),
            None,
            None,
            None,
            None,
        ) {
            self.emit(PushEvent::RunNodeUpdated(waiting_node));
        }
        if let Ok(waiting_run) =
            self.store
                .update_run_status(&run.id, RunStatus::WaitingApproval, None, None, None)
        {
            self.emit(PushEvent::RunUpdated(waiting_run));
        }

        let (item, rx) = self
            .attention
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::HumanGate,
                    workspace_id: ws_id,
                    workspace_name: effective_ws_name,
                    thread_id: run.thread_id.clone(),
                    thread_title: thr_title,
                    run_id: Some(run.id.clone()),
                    node_id: Some(node.id.clone()),
                    agent_id: run.primary_agent_id.clone(),
                    slot_key: None,
                    slot_label: None,
                    group_key: Some(run.id.clone()),
                    title: node.label.clone(),
                    question: prompt.to_owned(),
                    consequence: "批准后将继续执行工作流后续节点；拒绝将跳过剩余步骤。".to_owned(),
                    evidence_json: serde_json::json!({
                        "kind": "human_gate",
                        "node_key": node.node_key,
                        "deps": node.deps,
                    })
                    .to_string(),
                    options: vec![
                        AttentionOption {
                            id: "allow".to_owned(),
                            label: "批准继续".to_owned(),
                            description: Some("放行审批节点并执行后续步骤".to_owned()),
                            action: Some("allow".to_owned()),
                            high_impact: true,
                        },
                        AttentionOption {
                            id: "deny".to_owned(),
                            label: "拒绝并停止".to_owned(),
                            description: Some("跳过依赖此审批的后续节点".to_owned()),
                            action: Some("deny".to_owned()),
                            high_impact: false,
                        },
                    ],
                    original_input: run.prompt.clone(),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: Some(node.id.clone()),
                },
                true,
            )
            .await?;

        let (approved, gate_note) = tokio::select! {
            res = rx => match res {
                Ok(envelope) => {
                    let ok = matches!(
                        envelope.decision.action,
                        AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                    );
                    let trimmed_note = envelope
                        .decision
                        .note
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let note_mode = if trimmed_note.is_some() {
                        NoteDeliveryMode::InlineWithResponse
                    } else {
                        NoteDeliveryMode::None
                    };
                    let _ = envelope.ack_tx.send(Ok(note_mode));
                    (ok, trimmed_note)
                }
                Err(_) => (false, None),
            },
            _ = cancel_rx.changed() => {
                let _ = self.attention.expire_item(&item.id, "运行已取消").await;
                (false, None)
            }
        };

        if let Ok(resumed_run) =
            self.store
                .update_run_status(&run.id, RunStatus::Running, None, None, None)
        {
            self.emit(PushEvent::RunUpdated(resumed_run));
        }

        let next_node_status = if approved {
            NodeStatus::Succeeded
        } else {
            NodeStatus::Skipped
        };
        let gate_output = match gate_note {
            Some(n) => format!("{} — Note: {n}", if approved { "Approved" } else { "Rejected" }),
            None => (if approved { "Approved" } else { "Rejected" }).to_owned(),
        };
        if let Ok(updated_node) = self.store.update_run_node(
            &node.id,
            next_node_status,
            Some(&gate_output),
            None,
            None,
            None,
            None,
        ) {
            self.emit(PushEvent::RunNodeUpdated(updated_node));
        }

        Ok(approved)
    }

    fn raise_compare_candidate_pick(&self, run: &Run) {
        let Ok(nodes) = self.store.list_run_nodes_for_run(&run.id) else {
            return;
        };
        let succeeded: Vec<_> = nodes
            .into_iter()
            .filter(|n| n.kind == NodeKind::Agent && n.status == NodeStatus::Succeeded)
            .collect();
        if succeeded.len() < 2 {
            return;
        }
        let patches = self
            .store
            .list_patches_for_run(&run.id)
            .unwrap_or_default();
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        let options: Vec<AttentionOption> = succeeded
            .iter()
            .map(|n| {
                let patch = patches.iter().find(|p| p.node_id.as_deref() == Some(n.id.as_str()));
                let desc = patch
                    .map(|p| p.summary.clone())
                    .unwrap_or_else(|| n.output_md.chars().take(120).collect());
                AttentionOption {
                    id: n.id.clone(),
                    label: n.label.clone(),
                    description: Some(desc),
                    action: Some("choose_candidate".to_owned()),
                    high_impact: true,
                }
            })
            .collect();
        let evidence = serde_json::json!({
            "kind": "candidate_pick",
            "candidates": succeeded.iter().map(|n| {
                let patch = patches.iter().find(|p| p.node_id.as_deref() == Some(n.id.as_str()));
                serde_json::json!({
                    "node_id": n.id,
                    "label": n.label,
                    "agent_id": n.agent_id,
                    "model": n.model,
                    "patch_id": patch.map(|p| p.id.clone()),
                    "files_changed": patch.map(|p| p.files_changed.len()).unwrap_or(0),
                    "excerpt": n.output_md.chars().take(400).collect::<String>(),
                })
            }).collect::<Vec<_>>()
        });
        let _ = self.attention.raise(NewAttentionItem {
            kind: AttentionKind::CandidatePick,
            workspace_id: ws_id,
            workspace_name: ws_name,
            thread_id: run.thread_id.clone(),
            thread_title: thr_title,
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: run.primary_agent_id.clone(),
            slot_key: None,
            slot_label: None,
            group_key: Some(run.id.clone()),
            title: format!("选择对比方案（{} 份候选）", succeeded.len()),
            question: "多模型对比已完成，请查看各方案证据后选择要采纳的候选结果。".to_owned(),
            consequence: "采纳后可将该候选补丁应用到工作区；不预选任何高影响方案。".to_owned(),
            evidence_json: evidence.to_string(),
            options,
            original_input: run.prompt.clone(),
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: Some(run.id.clone()),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn raise_terminal_activity_and_summarize(
        self: &Arc<Self>,
        run: &Run,
        kind: AttentionKind,
        primary_agent: Option<String>,
        primary_binding: Option<AgentGatewayBinding>,
        cwd: &Path,
        output_text: String,
        changed_files: Vec<String>,
        error_detail: Option<String>,
    ) {
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        let agent_id = primary_agent.unwrap_or_else(|| "legato-demo".to_owned());
        let slot = current_slot_for_run(&self.agents, &agent_id, primary_binding.as_ref(), None);
        let slot_label = slot.label.clone();
        let slot_key = slot.cooldown_key();

        let title = match kind {
            AttentionKind::RunFailed => format!("运行失败 · {thr_title}"),
            _ => format!("运行已完成 · {thr_title}"),
        };
        let evidence = serde_json::json!({
            "changed_files": changed_files,
            "error_detail": error_detail,
            "shape": run.shape,
        });

        let Ok(item) = self.attention.raise(NewAttentionItem {
            kind,
            workspace_id: ws_id,
            workspace_name: ws_name,
            thread_id: run.thread_id.clone(),
            thread_title: thr_title,
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: Some(agent_id),
            slot_key: Some(slot_key),
            slot_label,
            group_key: Some(run.id.clone()),
            title,
            question: String::new(),
            consequence: String::new(),
            evidence_json: evidence.to_string(),
            options: Vec::new(),
            original_input: run.prompt.clone(),
            summary: None,
            summary_state: AttentionSummaryState::Summarizing,
            resolver_ref: None,
        }) else {
            return;
        };

        let engine = Arc::clone(self);
        let cwd_buf = cwd.to_path_buf();
        let prompt_orig = run.prompt.clone();
        let item_id = item.id.clone();
        let failed = kind == AttentionKind::RunFailed;
        tokio::spawn(async move {
            engine
                .run_hidden_model_summary(
                    &item_id,
                    slot,
                    &cwd_buf,
                    &prompt_orig,
                    &output_text,
                    &changed_files,
                    error_detail.as_deref(),
                    failed,
                )
                .await;
        });
    }

    /// Retry model summary generation for a completed/failed activity item (`attention.retry_summary`).
    pub async fn retry_item_summary(
        self: &Arc<Self>,
        item_id: &str,
    ) -> Result<legato_protocol::AttentionItem, RpcError> {
        let item = self.attention.get(item_id)?;
        let updated = self.attention.update_summary(
            item_id,
            AttentionSummaryState::Summarizing,
            None,
            None,
        )?;
        let run = item
            .run_id
            .as_deref()
            .and_then(|rid| self.store.get_run(rid).ok());
        let cwd = self
            .store
            .get_workspace(&item.workspace_id)
            .map(|w| PathBuf::from(w.root_path))
            .unwrap_or_else(|_| PathBuf::from("."));
        let agent_id = item
            .agent_id
            .clone()
            .or_else(|| run.as_ref().and_then(|r| r.primary_agent_id.clone()))
            .unwrap_or_else(|| "legato-demo".to_owned());
        let slot = current_slot_for_run(&self.agents, &agent_id, None, None);
        let output_text = run
            .as_ref()
            .and_then(|r| r.summary_md.clone())
            .unwrap_or_default();
        let error_detail = run.as_ref().and_then(|r| r.error_detail.clone());
        let changed_files: Vec<String> = serde_json::from_str::<serde_json::Value>(&item.evidence_json)
            .ok()
            .and_then(|v| {
                v.get("changed_files")
                    .and_then(|a| a.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
            })
            .unwrap_or_default();
        let failed = item.kind == AttentionKind::RunFailed;
        let orig_input = item.original_input.clone();
        let engine = Arc::clone(self);
        let id_owned = item_id.to_owned();
        tokio::spawn(async move {
            engine
                .run_hidden_model_summary(
                    &id_owned,
                    slot,
                    &cwd,
                    &orig_input,
                    &output_text,
                    &changed_files,
                    error_detail.as_deref(),
                    failed,
                )
                .await;
        });
        Ok(updated)
    }

    /// Generate a structured JSON completion summary (`headline`, `summary`, `outcome`, `next_steps`)
    /// using the session's OWN Harness & ExecutionSlot in a hidden, strictly read-only, zero-pollution
    /// call. Retries along the configured failover chain if the primary slot fails.
    ///
    /// STRICT INVARIANT: NEVER falls back to rule-based text concatenation; if every candidate slot
    /// fails or returns invalid JSON, sets `summary_state = Failed` with explicit retry support.
    #[allow(clippy::too_many_arguments)]
    async fn run_hidden_model_summary(
        &self,
        item_id: &str,
        primary_slot: legato_gateway::ExecutionSlot,
        cwd: &Path,
        original_input: &str,
        final_output: &str,
        changed_files: &[String],
        error_detail: Option<&str>,
        run_failed: bool,
    ) {
        let mut slots_to_try = vec![primary_slot];
        if let Some(gw) = self.agents.gateway() {
            let chain = gw.vault.get_auto_routing().failover_chain;
            for cand in chain.into_iter().filter(|s| s.enabled) {
                let key = cand.cooldown_key();
                if !slots_to_try.iter().any(|s| s.cooldown_key() == key) {
                    slots_to_try.push(cand);
                }
            }
        }

        let output_excerpt: String = final_output.chars().take(4_000).collect();
        let files_line = if changed_files.is_empty() {
            "None".to_owned()
        } else {
            changed_files.join(", ")
        };
        let err_line = error_detail.unwrap_or("None");
        let status_hint = if run_failed { "failed" } else { "succeeded" };
        let summary_prompt = format!(
            "You are generating a concise inbox completion notification summary for a completed Legato agent run.\n\
             Return ONLY a valid JSON object (no markdown fences, no prose outside JSON) with exact keys:\n\
             {{\"headline\": string, \"summary\": string, \"outcome\": \"succeeded\"|\"partial\"|\"failed\", \"next_steps\": string[]}}\n\n\
             Run status: {status_hint}\n\
             Original user input:\n{original_input}\n\n\
             Changed files: {files_line}\n\
             Error detail: {err_line}\n\n\
             Final output excerpt:\n{output_excerpt}\n"
        );

        let mut last_err = "no available slot for summary generation".to_owned();
        for slot in slots_to_try {
            let Ok(adapter) = self
                .agents
                .resolve_for_binding(&slot.agent_id, Some(&slot.binding))
            else {
                last_err = format!("slot `{}` unavailable", slot.agent_id);
                continue;
            };
            let (tx, _rx) = mpsc::unbounded_channel();
            // Strictly read-only, fresh, zero-pollution hidden run:
            // - does NOT touch native_bindings
            // - does NOT append messages or change last_assistant_agent
            // - does NOT create patches
            // - does NOT record slot failover cooldowns
            let req = AdapterRunRequest {
                agent_id: slot.agent_id.clone(),
                model: slot.model.clone(),
                reasoning_effort: Some("low".to_owned()),
                prompt: summary_prompt.clone(),
                system_context: Some(
                    "Respond strictly with one JSON object: {\"headline\":\"...\",\"summary\":\"...\",\"outcome\":\"succeeded|partial|failed\",\"next_steps\":[]}. Do not call any tools or edit any files."
                        .to_owned(),
                ),
                resume_session_id: None,
                isolation_mode: IsolationMode::ReadOnly,
                cwd: cwd.to_path_buf(),
                role_label: "LegatoHiddenSummary".to_owned(),
                binding_override: Some(slot.binding.clone()),
                attention_ctx: None,
                mcp_injection: None,
            };
            match tokio::time::timeout(Duration::from_secs(45), adapter.run_streaming(req, tx)).await
            {
                Ok(Ok(out)) => match parse_model_summary_json(&out.full_text) {
                    Ok(mut parsed) => {
                        parsed.generated_by_agent = Some(slot.agent_id.clone());
                        parsed.generated_by_slot = slot.label.clone().or_else(|| {
                            Some(format_slot_label(
                                &self.agents,
                                &slot.agent_id,
                                &slot.binding,
                            ))
                        });
                        let _ = self.attention.update_summary(
                            item_id,
                            AttentionSummaryState::Ready,
                            Some(&parsed),
                            None,
                        );
                        return;
                    }
                    Err(parse_err) => {
                        last_err = format!("model `{}` returned invalid summary JSON: {parse_err}", slot.agent_id);
                    }
                },
                Ok(Err(rpc_err)) => {
                    last_err = format!("slot `{}` failed: {}", slot.agent_id, rpc_err.detail);
                }
                Err(_) => {
                    last_err = format!("slot `{}` timed out generating summary", slot.agent_id);
                }
            }
        }

        // Strict policy: NEVER synthesize a fallback summary by rule concatenation!
        let _ = self.attention.update_summary(
            item_id,
            AttentionSummaryState::Failed,
            None,
            Some(&last_err),
        );
    }

    /// Execute a follow-up ask on a pending `AttentionItem`:
    /// - Prefer a strictly read-only, zero-pollution **bypass** run on the same agent & slot
    ///   (without interrupting the suspended primary process or polluting native_bindings / last_assistant_agent).
    /// - Fall back to **queued** execution when bypass is unavailable (slot cooling, unready, or
    ///   adapter does not support concurrent read-only bypass); queued asks auto-drain when the
    ///   thread's primary run finishes/resumes.
    pub async fn ask_followup(
        self: &Arc<Self>,
        params: AttentionAskParams,
    ) -> Result<AttentionAskResult, RpcError> {
        let item = self.attention.get(&params.item_id)?;
        let agent_id = item
            .agent_id
            .clone()
            .or_else(|| {
                item.run_id
                    .as_deref()
                    .and_then(|rid| self.store.get_run(rid).ok())
                    .and_then(|r| r.primary_agent_id)
            })
            .unwrap_or_else(|| "legato-demo".to_owned());

        let binding = parse_slot_binding_from_key(item.slot_key.as_deref()).unwrap_or_else(|| {
            self.agents
                .gateway()
                .map(|gw| gw.vault.binding_for_agent(&agent_id))
                .unwrap_or(AgentGatewayBinding::NativeOfficial)
        });
        let slot = current_slot_for_run(&self.agents, &agent_id, Some(&binding), None);
        let slot_key = slot.cooldown_key();

        let cooling = self
            .agents
            .gateway()
            .is_some_and(|gw| gw.slot_cooldowns.is_cooling_down(&slot_key));
        let can_bypass = !cooling
            && self.agents.is_slot_ready(&agent_id, &binding)
            && self
                .agents
                .resolve_for_binding(&agent_id, Some(&binding))
                .is_ok_and(|a| a.supports_read_only_bypass());

        let mode = if can_bypass {
            AttentionAskMode::Bypass
        } else {
            AttentionAskMode::Queued
        };

        let (result, created_new) = self.attention.record_ask(
            &params,
            Some(&agent_id),
            Some(&slot_key),
            mode,
        )?;
        if !created_new {
            return Ok(result);
        }

        // Mirror the user's follow-up question into the original thread with a `followup_question` tag.
        if let Ok(q_msg) = self.store.append_tagged_message(
            &item.thread_id,
            item.run_id.as_deref(),
            item.node_id.as_deref(),
            MessageRole::User,
            None,
            &params.question,
            Some("followup_question"),
        ) {
            self.emit(PushEvent::MessageCreated(q_msg));
        }

        if mode == AttentionAskMode::Bypass
            && let Some(ask_msg) = result.message.clone()
        {
            let engine = Arc::clone(self);
            tokio::spawn(async move {
                engine
                    .execute_bypass_ask_task(item, ask_msg, slot)
                    .await;
            });
        }

        Ok(result)
    }

    async fn execute_bypass_ask_task(
        &self,
        item: legato_protocol::AttentionItem,
        ask_msg: legato_protocol::AttentionMessage,
        slot: legato_gateway::ExecutionSlot,
    ) {
        let cwd = self
            .store
            .get_workspace(&item.workspace_id)
            .map(|w| PathBuf::from(w.root_path))
            .unwrap_or_else(|_| PathBuf::from("."));

        // Gather compact recent thread context + pending request question & evidence (read-only).
        let recent_turns = self
            .store
            .list_messages(&item.thread_id)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| {
                let who = m.agent_id.as_deref().unwrap_or(match m.role {
                    MessageRole::User => "User",
                    MessageRole::Assistant => "Assistant",
                    MessageRole::System => "System",
                    MessageRole::Tool => "Tool",
                });
                let snippet: String = m.content_md.chars().take(400).collect();
                format!("[{who}]: {snippet}")
            })
            .collect::<Vec<_>>()
            .join("\n");

        let bypass_prompt = format!(
            "The user is asking a clarifying follow-up question about a pending approval/question request in their Inbox.\n\
             Answer concisely and accurately based ONLY on read-only inspection and the request context below. Do NOT edit files or execute destructive commands.\n\n\
             ## Pending Request\n\
             - Title: {}\n\
             - Question: {}\n\
             - Consequence: {}\n\
             - Evidence: {}\n\n\
             ## Recent Thread Context\n\
             {}\n\n\
             ## User Follow-Up Question\n\
             {}\n",
            item.title,
            item.question,
            item.consequence,
            item.evidence_json,
            recent_turns,
            ask_msg.question
        );

        let bypass_run_id = format!("bypass_{}", uuid::Uuid::new_v4().simple());
        let Ok(adapter) = self
            .agents
            .resolve_for_binding(&slot.agent_id, Some(&slot.binding))
        else {
            let _ = self.attention.finish_ask(
                &ask_msg.id,
                AttentionAskStatus::Failed,
                Some("目标执行者当前不可用"),
                Some(&bypass_run_id),
            );
            return;
        };

        let (tx, _rx) = mpsc::unbounded_channel();
        // Strictly read-only, zero-pollution bypass request:
        // NEVER touches native_bindings, NEVER updates last_assistant_agent,
        // NEVER creates patches, NEVER records failover cooldowns.
        let req = AdapterRunRequest {
            agent_id: slot.agent_id.clone(),
            model: slot.model.clone(),
            reasoning_effort: None,
            prompt: bypass_prompt,
            system_context: Some(
                "You are answering a read-only follow-up question from Legato's Inbox. Do not modify files or run mutating commands."
                    .to_owned(),
            ),
            resume_session_id: None,
            isolation_mode: IsolationMode::ReadOnly,
            cwd,
            role_label: "LegatoBypassAsk".to_owned(),
            binding_override: Some(slot.binding.clone()),
            attention_ctx: None,
            mcp_injection: None,
        };

        match tokio::time::timeout(Duration::from_secs(60), adapter.run_streaming(req, tx)).await {
            Ok(Ok(out)) => {
                let answer = out.full_text.trim().to_owned();
                if let Ok(a_msg) = self.store.append_tagged_message(
                    &item.thread_id,
                    item.run_id.as_deref(),
                    item.node_id.as_deref(),
                    MessageRole::Assistant,
                    Some(&slot.agent_id),
                    &answer,
                    Some("followup_answer"),
                ) {
                    self.emit(PushEvent::MessageCreated(a_msg));
                }
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Answered,
                    Some(&answer),
                    Some(&bypass_run_id),
                );
            }
            Ok(Err(err)) => {
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Failed,
                    Some(&format!("旁路回答失败：{}", err.detail)),
                    Some(&bypass_run_id),
                );
            }
            Err(_) => {
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Failed,
                    Some("旁路回答超时"),
                    Some(&bypass_run_id),
                );
            }
        }
    }

    /// Execute any queued follow-up asks for `thread_id` once the primary session is no longer suspended.
    pub async fn drain_queued_asks_for_thread(&self, thread_id: &str) {
        let Ok(queued) = self.store.list_queued_asks_for_thread(thread_id) else {
            return;
        };
        for ask_msg in queued {
            let Ok(item) = self.attention.get(&ask_msg.item_id) else {
                continue;
            };
            let agent_id = ask_msg
                .responder_agent_id
                .clone()
                .or_else(|| item.agent_id.clone())
                .unwrap_or_else(|| "legato-demo".to_owned());
            let binding = parse_slot_binding_from_key(
                ask_msg.responder_slot_key.as_deref().or(item.slot_key.as_deref()),
            )
            .unwrap_or(AgentGatewayBinding::NativeOfficial);
            let slot = current_slot_for_run(&self.agents, &agent_id, Some(&binding), None);
            self.execute_bypass_ask_task(item, ask_msg, slot).await;
        }
    }
}

fn parse_slot_binding_from_key(slot_key: Option<&str>) -> Option<AgentGatewayBinding> {
    let key = slot_key?;
    if key.ends_with("::native_official") {
        return Some(AgentGatewayBinding::NativeOfficial);
    }
    if let Some((_, target_id)) = key.split_once("::gateway::")
        && !target_id.is_empty()
    {
        return Some(AgentGatewayBinding::LegatoGateway {
            target_id: target_id.to_owned(),
            default_model: None,
        });
    }
    None
}

/// Parse strict structured summary JSON returned by the model (stripping optional code fences).
pub fn parse_model_summary_json(raw: &str) -> Result<AttentionSummary, String> {
    let trimmed = raw.trim();
    let candidate = if let Some(start) = trimmed.find('{')
        && let Some(end) = trimmed.rfind('}')
        && end > start
    {
        &trimmed[start..=end]
    } else {
        trimmed
    };
    let val: serde_json::Value =
        serde_json::from_str(candidate).map_err(|e| e.to_string())?;
    let headline = val
        .get("headline")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'headline'".to_owned())?
        .to_owned();
    let summary = val
        .get("summary")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'summary'".to_owned())?
        .to_owned();
    let outcome = match val.get("outcome").and_then(serde_json::Value::as_str) {
        Some("succeeded") => AttentionSummaryOutcome::Succeeded,
        Some("partial") => AttentionSummaryOutcome::Partial,
        Some("failed") => AttentionSummaryOutcome::Failed,
        other => return Err(format!("invalid or missing 'outcome': {other:?}")),
    };
    let next_steps = val
        .get("next_steps")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(AttentionSummary {
        headline,
        summary,
        outcome,
        next_steps,
        generated_by_agent: None,
        generated_by_slot: None,
    })
}

fn resolve_agent_selections(
    agents: &AgentRegistry,
    input: &[AgentSelection],
    prompt: &str,
    isolation_mode: IsolationMode,
) -> Vec<AgentSelection> {
    if input.is_empty() {
        let decision = resolve_auto_route(agents, prompt, isolation_mode);
        return vec![AgentSelection {
            agent_id: decision.slot.agent_id,
            model: decision.slot.model,
            reasoning_effort: None,
            role_tag: Some(decision.reason),
            binding_override: Some(decision.slot.binding),
        }];
    }
    input
        .iter()
        .take(4)
        .map(|sel| {
            if sel.agent_id.eq_ignore_ascii_case("auto") {
                let decision = resolve_auto_route(agents, prompt, isolation_mode);
                AgentSelection {
                    agent_id: decision.slot.agent_id,
                    model: sel.model.clone().or(decision.slot.model),
                    reasoning_effort: sel.reasoning_effort.clone(),
                    role_tag: sel.role_tag.clone().or(Some(decision.reason)),
                    binding_override: sel.binding_override.clone().or(Some(decision.slot.binding)),
                }
            } else {
                sel.clone()
            }
        })
        .collect()
}
