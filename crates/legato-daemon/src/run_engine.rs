use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use legato_db::Store;
use legato_gateway::{
    AgentGatewayBinding, FailoverPolicyMode as GwFailoverPolicyMode, classify_cli_failure,
};
use legato_protocol::{
    AgentSelection, ApprovalKind, EntityReference, ErrorCode, FailoverOfferEvent, HandoffMode,
    IsolationMode, MessageRole, NodeKind, NodeStatus, PushEvent, RpcError, Run, RunDeltaEvent,
    RunHandoffContinueParams, RunNode, RunShape, RunStartParams, RunStartResult, RunStatus,
    WorkflowDef, WorkflowNode,
};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};

use crate::adapter::{AdapterRunRequest, AgentRegistry};
use crate::auto_routing::{
    current_slot_for_run, format_slot_label, from_gw_failure_kind, from_gw_slot,
    next_failover_candidate, resolve_auto_route, to_gw_binding,
};
use crate::context_spine::prepare_agent_context;
use crate::isolation::{
    SnapshotManifest, WorktreeLease, capture_snapshot, diff_workspace_against_manifest,
    prepare_isolated_slot,
};

#[derive(Debug)]
pub struct RunEngine {
    store: Store,
    agents: Arc<AgentRegistry>,
    home_dir: PathBuf,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
    event_seq: Arc<AtomicU64>,
    active_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    gate_waiters: Mutex<HashMap<String, oneshot::Sender<bool>>>,
}

impl RunEngine {
    #[must_use]
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        home_dir: PathBuf,
        events_tx: broadcast::Sender<(u64, PushEvent)>,
        event_seq: Arc<AtomicU64>,
    ) -> Self {
        Self {
            store,
            agents,
            home_dir,
            events_tx,
            event_seq,
            active_cancels: Mutex::new(HashMap::new()),
            gate_waiters: Mutex::new(HashMap::new()),
        }
    }

    pub async fn active_run_count(&self) -> usize {
        self.active_cancels.lock().await.len()
    }

    pub fn emit(&self, event: PushEvent) {
        let seq = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = self.events_tx.send((seq, event));
    }

    /// Notify a suspended DAG `Gate` node when its approval is resolved.
    pub async fn notify_approval_resolved(&self, approval_id: &str, approved: bool) {
        let waiter = self.gate_waiters.lock().await.remove(approval_id);
        if let Some(tx) = waiter {
            let _ = tx.send(approved);
        }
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

        let engine = Arc::clone(self);
        let run_clone = run.clone();
        let nodes_clone = nodes.clone();
        let workspace_label = workspace.name.clone();
        let project_id = thread.project_id.clone();
        let references = params.references;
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
                    project_id,
                    references,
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
            workflow_yaml: None,
            workflow_def_id: None,
            references: Vec::new(),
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
        project_id: Option<String>,
        references: Vec<EntityReference>,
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
                        project_id.as_deref(),
                        &references,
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
                    project_id.as_deref(),
                    &references,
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
                    project_id.as_deref(),
                    &references,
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
                    project_id.as_deref(),
                    &references,
                    &reasoning_map,
                    &binding_map,
                    pre_snapshot.as_ref(),
                    cancel_rx.clone(),
                )
                .await
            }
        };

        // Capture post-run Patch if workspace files changed relative to pre-run snapshot.
        if let Some(before) = pre_snapshot
            && let Ok(computed) = diff_workspace_against_manifest(&self.store, &exec_cwd, &before)
            && !computed.files_changed.is_empty()
        {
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

        let final_run = match outcome {
            Ok(summary) => {
                let status = if *cancel_rx.borrow() {
                    RunStatus::Cancelled
                } else {
                    RunStatus::Succeeded
                };
                if status == RunStatus::Succeeded
                    && let Ok(msg) = self.store.append_message(
                        &run.thread_id,
                        Some(&run.id),
                        None,
                        MessageRole::Assistant,
                        run.primary_agent_id.as_deref(),
                        &summary,
                    )
                {
                    self.emit(PushEvent::MessageCreated(msg));
                }
                self.store
                    .update_run_status(&run.id, status, Some(&summary), None, None)
            }
            Err(err) => {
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
            self.emit(PushEvent::RunUpdated(updated));
        }
        if let Ok(thread) = self.store.set_thread_active_run(&run.thread_id, None) {
            self.emit(PushEvent::ThreadUpdated(thread));
        }
        self.active_cancels.lock().await.remove(&run.id);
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
        project_id: Option<&str>,
        references: &[EntityReference],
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
            let proj_c = project_id.map(str::to_owned);
            let refs_c = references.to_vec();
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
                        proj_c.as_deref(),
                        &refs_c,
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
        project_id: Option<&str>,
        references: &[EntityReference],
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
                project_id,
                references,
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
                project_id,
                references,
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
        project_id: Option<&str>,
        references: &[EntityReference],
        reasoning_map: &HashMap<String, Option<String>>,
        binding_map: &HashMap<String, Option<AgentGatewayBinding>>,
        pre_snapshot: Option<&SnapshotManifest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let mut outputs: Vec<String> = Vec::new();
        let mut completed: std::collections::HashSet<String> = std::collections::HashSet::new();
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
                let proj_c = project_id.map(str::to_owned);
                let refs_c = references.to_vec();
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
                                    proj_c.as_deref(),
                                    &refs_c,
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
        project_id: Option<&str>,
        references: &[EntityReference],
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
            let mut prepared = prepare_agent_context(
                &self.store,
                &run.id,
                &run.thread_id,
                project_id,
                &agent_id,
                Some(&slot_key),
                cwd,
                references,
            )?;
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
                    let events_tx = self.events_tx.clone();
                    let event_seq = Arc::clone(&self.event_seq);
                    let run_id = run.id.clone();
                    let node_id = node.id.clone();
                    let thread_id = run.thread_id.clone();
                    let agent_id_opt = Some(agent_id.clone());

                    let forwarder = tokio::spawn(async move {
                        while let Some(chunk) = chunk_rx.recv().await {
                            let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                            let _ = events_tx.send((
                                seq,
                                PushEvent::RunDelta(RunDeltaEvent {
                                    run_id: run_id.clone(),
                                    node_id: node_id.clone(),
                                    thread_id: thread_id.clone(),
                                    agent_id: agent_id_opt.clone(),
                                    chunk,
                                    done: false,
                                }),
                            ));
                        }
                    });

                    let req = AdapterRunRequest {
                        agent_id: agent_id.clone(),
                        model: current_slot.model.clone().or_else(|| node.model.clone()),
                        reasoning_effort: reasoning_map.get(&agent_id).cloned().flatten(),
                        prompt: node
                            .input_text
                            .clone()
                            .unwrap_or_else(|| run.prompt.clone()),
                        system_context: prepared.system_context,
                        resume_session_id: prepared.resume_session_id,
                        isolation_mode: run.isolation_mode,
                        cwd: cwd.to_path_buf(),
                        role_label: role_label.to_owned(),
                        binding_override: Some(current_slot.binding.clone()),
                    };

                    let run_res = adapter.run_streaming(req, chunk_tx).await;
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
                    // Persist native CLI session binding tagged with exact slot_key (agent + compute source)
                    // so switching compute source never reuses an incompatible native session.
                    if let Some(native_sid) = &out.native_session_id {
                        let meta_json = serde_json::json!({ "slot_key": slot_key }).to_string();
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
                                failover_banner = Some((from_label, summary));
                                current_slot = next_slot;
                                continue;
                            }

                            // SmartTiered mid-write (changed_files_count > 0) or ManualOnly:
                            // Do NOT blindly mix edits — emit a crisp 1-click FailoverOffered event!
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
                            if let Ok(payload) = serde_json::to_string(&offer) {
                                let _ = self.store.append_event(
                                    &run.id,
                                    Some(&node.id),
                                    &run.thread_id,
                                    "failover_offered",
                                    &payload,
                                );
                            }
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
        let approval = self
            .store
            .create_approval(
                &run.id,
                Some(&node.id),
                &run.thread_id,
                ApprovalKind::HumanGate,
                &node.label,
                prompt,
                workspace_label,
                r#"{"kind":"human_gate"}"#,
            )
            .map_err(RpcError::from)?;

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

        let (tx, rx) = oneshot::channel::<bool>();
        self.gate_waiters
            .lock()
            .await
            .insert(approval.id.clone(), tx);
        self.emit(PushEvent::ApprovalChanged(approval.clone()));

        let approved = tokio::select! {
            res = rx => res.unwrap_or(false),
            _ = cancel_rx.changed() => {
                self.gate_waiters.lock().await.remove(&approval.id);
                false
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
        if let Ok(updated_node) = self.store.update_run_node(
            &node.id,
            next_node_status,
            Some(if approved { "Approved" } else { "Rejected" }),
            None,
            None,
            None,
            None,
        ) {
            self.emit(PushEvent::RunNodeUpdated(updated_node));
        }

        Ok(approved)
    }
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
