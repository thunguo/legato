use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use legato_db::Store;
use legato_protocol::{
    AgentSelection, ApprovalKind, ErrorCode, MessageRole, NodeKind, NodeStatus, PushEvent,
    RpcError, Run, RunDeltaEvent, RunNode, RunShape, RunStartParams, RunStartResult, RunStatus,
    WorkflowDef, WorkflowNode,
};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot, watch};

use crate::adapter::{AdapterRunRequest, AgentRegistry};

#[derive(Debug)]
pub struct RunEngine {
    store: Store,
    agents: Arc<AgentRegistry>,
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
        events_tx: broadcast::Sender<(u64, PushEvent)>,
        event_seq: Arc<AtomicU64>,
    ) -> Self {
        Self {
            store,
            agents,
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

        // Validate DAG YAML up front before creating any DB records.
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

        let selections = normalize_agent_selections(&params.agents);
        let primary_agent = selections.first().map(|s| s.agent_id.as_str());

        // Persist user prompt message and broadcast immediately.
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

        // Create Run record.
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

        // Materialize nodes according to polymorphic RunShape.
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

        // Spawn asynchronous execution so `run.start` returns immediately and streams push events.
        let engine = Arc::clone(self);
        let run_clone = run.clone();
        let nodes_clone = nodes.clone();
        let workspace_label = workspace.name.clone();
        let dag_meta = parsed_dag;

        tokio::spawn(async move {
            engine
                .execute_run_task(
                    run_clone,
                    nodes_clone,
                    cwd,
                    workspace_label,
                    dag_meta,
                    cancel_rx,
                )
                .await;
        });

        Ok(RunStartResult { run, nodes })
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
                    let node = self
                        .store
                        .create_run_node(
                            &run.id,
                            &key,
                            NodeKind::Agent,
                            &format!("Candidate {} · {}", idx + 1, sel.agent_id),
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
                    let node = self
                        .store
                        .create_run_node(
                            &run.id,
                            &key,
                            NodeKind::Agent,
                            &format!("Perspective {} · {}", idx + 1, sel.agent_id),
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

    async fn execute_run_task(
        self: Arc<Self>,
        run: Run,
        nodes: Vec<RunNode>,
        cwd: PathBuf,
        workspace_label: String,
        dag_meta: Option<(WorkflowDef, Vec<String>)>,
        cancel_rx: watch::Receiver<bool>,
    ) {
        if let Ok(running) =
            self.store
                .update_run_status(&run.id, RunStatus::Running, None, None, None)
        {
            self.emit(PushEvent::RunUpdated(running));
        }

        let outcome: Result<String, RpcError> = match run.shape {
            RunShape::Single => {
                if let Some(node) = nodes.first() {
                    self.execute_agent_node(&run, node, &cwd, "Primary Answer", cancel_rx.clone())
                        .await
                } else {
                    Err(RpcError::new(
                        ErrorCode::InternalError,
                        "single run missing node",
                    ))
                }
            }
            RunShape::Compare => {
                self.execute_parallel_nodes(&run, &nodes, &cwd, cancel_rx.clone())
                    .await
            }
            RunShape::Discuss => {
                self.execute_discuss_run(&run, &nodes, &cwd, cancel_rx.clone())
                    .await
            }
            RunShape::Dag => {
                let _ = dag_meta;
                self.execute_dag_nodes(&run, &nodes, &cwd, &workspace_label, cancel_rx.clone())
                    .await
            }
        };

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

    async fn execute_parallel_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let mut handles = Vec::with_capacity(nodes.len());
        for node in nodes {
            let engine = Arc::clone(self);
            let run_c = run.clone();
            let node_c = node.clone();
            let cwd_c = cwd.to_path_buf();
            let cancel_c = cancel_rx.clone();
            handles.push(tokio::spawn(async move {
                engine
                    .execute_agent_node(&run_c, &node_c, &cwd_c, &node_c.label, cancel_c)
                    .await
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

    async fn execute_discuss_run(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let (perspectives, synth_opt) = match nodes.split_last() {
            Some((last, rest)) if last.node_key == "synthesis" => (rest, Some(last)),
            _ => (nodes, None),
        };

        let round_one = self
            .execute_parallel_nodes(run, perspectives, cwd, cancel_rx.clone())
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
                "Cross-Discussion Synthesis",
                cancel_rx,
            )
            .await
        } else {
            Ok(round_one)
        }
    }

    async fn execute_dag_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        cwd: &Path,
        workspace_label: &str,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let mut outputs: Vec<String> = Vec::new();
        let mut rejected_gate = false;

        for node in nodes {
            if *cancel_rx.borrow() || rejected_gate {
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
                continue;
            }

            match node.kind {
                NodeKind::Agent => {
                    let out = self
                        .execute_agent_node(run, node, cwd, &node.label, cancel_rx.clone())
                        .await?;
                    outputs.push(format!("## {}\n\n{out}", node.label));
                }
                NodeKind::Command => {
                    let out = self.execute_command_node(run, node, cwd).await?;
                    outputs.push(format!("## {} (Command)\n\n```\n{out}\n```", node.label));
                }
                NodeKind::Gate => {
                    let approved = self
                        .execute_gate_node(run, node, workspace_label, cancel_rx.clone())
                        .await?;
                    if approved {
                        outputs.push(format!("## {} (Gate)\n\nApproved.", node.label));
                    } else {
                        outputs.push(format!("## {} (Gate)\n\nRejected by reviewer.", node.label));
                        rejected_gate = true;
                    }
                }
            }
        }

        Ok(outputs.join("\n\n"))
    }

    async fn execute_agent_node(
        &self,
        run: &Run,
        node: &RunNode,
        cwd: &Path,
        role_label: &str,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<String, RpcError> {
        let agent_id = node.agent_id.as_deref().unwrap_or("legato-demo");
        let adapter = self.agents.resolve(agent_id)?;

        if let Ok(running) =
            self.store
                .update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)
        {
            self.emit(PushEvent::RunNodeUpdated(running));
        }

        let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<String>();
        let events_tx = self.events_tx.clone();
        let event_seq = Arc::clone(&self.event_seq);
        let run_id = run.id.clone();
        let node_id = node.id.clone();
        let thread_id = run.thread_id.clone();
        let agent_id_opt = Some(agent_id.to_owned());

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
            agent_id: agent_id.to_owned(),
            model: node.model.clone(),
            prompt: node
                .input_text
                .clone()
                .unwrap_or_else(|| run.prompt.clone()),
            system_context: None,
            cwd: cwd.to_path_buf(),
            role_label: role_label.to_owned(),
        };

        let result = adapter.run_streaming(req, chunk_tx).await;
        let _ = forwarder.await;

        self.emit(PushEvent::RunDelta(RunDeltaEvent {
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            thread_id: run.thread_id.clone(),
            agent_id: Some(agent_id.to_owned()),
            chunk: String::new(),
            done: true,
        }));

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
                Ok(out.full_text)
            }
            Err(err) => {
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
                Err(err)
            }
        }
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

fn normalize_agent_selections(input: &[AgentSelection]) -> Vec<AgentSelection> {
    if input.is_empty() {
        return vec![AgentSelection {
            agent_id: "legato-demo".to_owned(),
            model: Some("studio-v2-preview".to_owned()),
        }];
    }
    input.iter().take(4).cloned().collect()
}
