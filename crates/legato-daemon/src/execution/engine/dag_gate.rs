use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use legato_db::NewAttentionItem;
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    IsolationMode, MessageRole, NodeKind, NodeStatus, NoteDeliveryMode, PermissionMode, PushEvent,
    RpcError, Run, RunNode, RunStatus,
};
use tokio::sync::watch;

use super::RunEngine;
use crate::execution::isolation::SnapshotManifest;

impl RunEngine {
    /// (when the original in-memory task & `oneshot` waiter are no longer present).
    pub async fn resume_reattached_dag_gate(
        self: &Arc<Self>,
        run_id: &str,
        node_id: &str,
        approved: bool,
        note: Option<&str>,
    ) -> Result<(), RpcError> {
        let rid = run_id.to_owned();
        let nid = node_id.to_owned();
        let (run, node) = self
            .store
            .run_read(move |s| Ok((s.get_run(&rid)?, s.get_run_node(&nid)?)))
            .await
            .map_err(RpcError::from)?;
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
            Some(n) => format!(
                "{} — Note: {n}",
                if approved { "Approved" } else { "Rejected" }
            ),
            None => (if approved { "Approved" } else { "Rejected" }).to_owned(),
        };
        let nid_upd = node.id.clone();
        let rid_all = run.id.clone();
        let tid_all = run.thread_id.clone();
        let (updated_node, all_nodes, thread) = self
            .store
            .run_write(move |s| {
                let updated = s
                    .update_run_node(
                        &nid_upd,
                        next_node_status,
                        Some(&gate_output),
                        None,
                        None,
                        None,
                        None,
                    )
                    .ok();
                let all_nodes = s.list_run_nodes_for_run(&rid_all)?;
                let thread = s.get_thread(&tid_all)?;
                Ok((updated, all_nodes, thread))
            })
            .await
            .map_err(RpcError::from)?;
        if let Some(updated_node) = updated_node {
            self.emit(PushEvent::RunNodeUpdated(updated_node));
        }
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
                    let rem_id = rem.id.clone();
                    if let Ok(skipped) = engine
                        .store
                        .run_write(move |s| {
                            s.update_run_node(
                                &rem_id,
                                NodeStatus::Skipped,
                                None,
                                None,
                                None,
                                None,
                                None,
                            )
                        })
                        .await
                    {
                        engine.emit(PushEvent::RunNodeUpdated(skipped));
                    }
                }
                Ok(format!("## {} (Gate)\n\nRejected by reviewer.", node.label))
            } else if remaining.is_empty() {
                Ok(format!("## {} (Gate)\n\nApproved.", node.label))
            } else {
                completed_keys.insert(node.node_key.clone());
                let resume_ctx = super::RunExecutionContext {
                    cwd: cwd.clone(),
                    workspace_label: ws_label.clone(),
                    workspace_id: ws_id.clone(),
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                    reasoning_map: HashMap::new(),
                    binding_map: HashMap::new(),
                    sandbox_auto_allow: true,
                    auto_verify: true,
                    verify_command: None,
                    cancel_rx: cancel_rx.clone(),
                };
                engine
                    .execute_dag_nodes_with_completed(
                        &run_clone,
                        &remaining,
                        completed_keys,
                        &resume_ctx,
                        None,
                    )
                    .await
            };

            let (terminal_kind, terminal_output, terminal_error, final_run) = match outcome {
                Ok(summary) => {
                    let tid = run_clone.thread_id.clone();
                    let rid = run_clone.id.clone();
                    let primary = run_clone.primary_agent_id.clone();
                    let summary_db = summary.clone();
                    let (msg_opt, res) = engine
                        .store
                        .run_write(move |s| {
                            let msg_opt = s
                                .append_message(
                                    &tid,
                                    Some(&rid),
                                    None,
                                    MessageRole::Assistant,
                                    primary.as_deref(),
                                    &summary_db,
                                )
                                .ok();
                            let updated = s.update_run_status(
                                &rid,
                                RunStatus::Succeeded,
                                Some(&summary_db),
                                None,
                                None,
                            )?;
                            Ok((msg_opt, updated))
                        })
                        .await
                        .map(|(m, u)| (m, Ok(u)))
                        .unwrap_or_else(|e| (None, Err(e)));
                    if let Some(msg) = msg_opt {
                        engine.emit(PushEvent::MessageCreated(msg));
                    }
                    (Some(AttentionKind::RunCompleted), summary, None, res)
                }
                Err(err) => {
                    let rid = run_clone.id.clone();
                    let detail = err.detail.clone();
                    let res = engine
                        .store
                        .run_write(move |s| {
                            s.update_run_status(
                                &rid,
                                RunStatus::Failed,
                                None,
                                Some("AGENT_EXECUTION_FAILED"),
                                Some(&detail),
                            )
                        })
                        .await;
                    (
                        Some(AttentionKind::RunFailed),
                        String::new(),
                        Some(err.detail),
                        res,
                    )
                }
            };
            if let Ok(updated) = final_run {
                engine.emit(PushEvent::RunUpdated(updated.clone()));
                if let Some(kind) = terminal_kind {
                    engine.raise_terminal_activity_and_summarize(
                        super::summary::TerminalActivityInput {
                            run: &updated,
                            kind,
                            primary_agent: updated.primary_agent_id.clone(),
                            primary_binding: None,
                            cwd: &cwd,
                            output_text: terminal_output,
                            changed_files: Vec::new(),
                            error_detail: terminal_error,
                        },
                    );
                }
            }
            let tid_clear = run_clone.thread_id.clone();
            if let Ok(t) = engine
                .store
                .run_write(move |s| s.set_thread_active_run(&tid_clear, None))
                .await
            {
                engine.emit(PushEvent::ThreadUpdated(t));
            }
            engine.active_cancels.lock().await.remove(&run_clone.id);
            engine
                .drain_queued_asks_for_thread(&run_clone.thread_id)
                .await;
            engine
                .drain_queued_notes_for_thread(&run_clone.thread_id)
                .await;
        });
        Ok(())
    }

    /// Execute a DAG workflow's nodes in topological dependency order.
    pub(super) async fn execute_dag_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        self.execute_dag_nodes_with_completed(
            run,
            nodes,
            std::collections::HashSet::new(),
            ctx,
            pre_snapshot,
        )
        .await
    }

    async fn execute_dag_nodes_with_completed(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        mut completed: std::collections::HashSet<String>,
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        let mut outputs: Vec<String> = Vec::new();
        let mut remaining: Vec<RunNode> = nodes.to_vec();
        let mut rejected_gate = false;

        while !remaining.is_empty() {
            if *ctx.cancel_rx.borrow() || rejected_gate {
                for node in remaining.drain(..) {
                    let nid = node.id.clone();
                    if let Ok(skipped) = self
                        .store
                        .run_write(move |s| {
                            s.update_run_node(
                                &nid,
                                NodeStatus::Skipped,
                                None,
                                None,
                                None,
                                None,
                                None,
                            )
                        })
                        .await
                    {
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
                let ctx_c = ctx.clone();
                let snap_c = pre_snapshot.cloned();

                handles.push(tokio::spawn(async move {
                    let key = node.node_key.clone();
                    match node.kind {
                        NodeKind::Agent | NodeKind::Discuss | NodeKind::Compare => {
                            let out = engine
                                .execute_agent_node(
                                    &run_c,
                                    &node,
                                    &ctx_c,
                                    snap_c.as_ref(),
                                    &node.label,
                                )
                                .await?;
                            Ok::<_, RpcError>((key, format!("## {}\n\n{out}", node.label), false))
                        }
                        NodeKind::Command => {
                            let out = engine
                                .execute_command_node(&run_c, &node, &ctx_c.cwd)
                                .await?;
                            Ok((
                                key,
                                format!("## {} (Command)\n\n```\n{out}\n```", node.label),
                                false,
                            ))
                        }
                        NodeKind::Gate => {
                            let approved = engine
                                .execute_gate_node(
                                    &run_c,
                                    &node,
                                    &ctx_c.workspace_label,
                                    ctx_c.cancel_rx.clone(),
                                )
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

    pub(super) async fn execute_gate_node(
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

        let nid_wait = node.id.clone();
        let rid_wait = run.id.clone();
        let prompt_wait = prompt.to_owned();
        if let Ok((waiting_node, waiting_run)) = self
            .store
            .run_write(move |s| {
                let wn = s
                    .update_run_node(
                        &nid_wait,
                        NodeStatus::WaitingApproval,
                        Some(&prompt_wait),
                        None,
                        None,
                        None,
                        None,
                    )
                    .ok();
                let wr = s
                    .update_run_status(&rid_wait, RunStatus::WaitingApproval, None, None, None)
                    .ok();
                Ok((wn, wr))
            })
            .await
        {
            if let Some(wn) = waiting_node {
                self.emit(PushEvent::RunNodeUpdated(wn));
            }
            if let Some(wr) = waiting_run {
                self.emit(PushEvent::RunUpdated(wr));
            }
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

        let next_node_status = if approved {
            NodeStatus::Succeeded
        } else {
            NodeStatus::Skipped
        };
        let gate_output = match gate_note {
            Some(n) => format!(
                "{} — Note: {n}",
                if approved { "Approved" } else { "Rejected" }
            ),
            None => (if approved { "Approved" } else { "Rejected" }).to_owned(),
        };
        let rid_resume = run.id.clone();
        let nid_upd = node.id.clone();
        if let Ok((resumed_run, updated_node)) = self
            .store
            .run_write(move |s| {
                let rr = s
                    .update_run_status(&rid_resume, RunStatus::Running, None, None, None)
                    .ok();
                let un = s
                    .update_run_node(
                        &nid_upd,
                        next_node_status,
                        Some(&gate_output),
                        None,
                        None,
                        None,
                        None,
                    )
                    .ok();
                Ok((rr, un))
            })
            .await
        {
            if let Some(rr) = resumed_run {
                self.emit(PushEvent::RunUpdated(rr));
            }
            if let Some(un) = updated_node {
                self.emit(PushEvent::RunNodeUpdated(un));
            }
        }

        Ok(approved)
    }
}
