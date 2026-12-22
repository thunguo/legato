//! M2.4 Workflow / DAG Execution Engine:
//! - Structured `NodeArtifact` persistence on every completed node + automatic Upstream→Downstream injection
//! - Topology-aware Worktree isolation (serial chain shares workflow worktree; parallel write branches run in child worktrees and elastically merge back)
//! - Bounded `on_fail` self-healing loop (default max 2 retries, real `stderr` injection into `target_node_key`, automatic Inbox escalation when exhausted)
//! - Polymorphic nodes (`Agent`, `Command`, `Gate`, `Discuss`, `Compare`)
//! - Checkpoint Resume (`workflow.resume_from_node`) preserving upstream `NodeArtifact`s

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use legato_db::NewAttentionItem;
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionSummaryState, ErrorCode,
    IsolationMode, MessageRole, NodeArtifact, NodeKind, NodeStatus, NodeVerdict, NoteDeliveryMode,
    PermissionMode, PushEvent, RpcError, Run, RunNode, RunShape, RunStartResult, RunStatus,
    WorkflowDef, WorkflowNode, WorkflowResumeParams, Workspace,
};
use tokio::sync::watch;

use super::RunEngine;
use crate::execution::isolation::{
    SnapshotManifest, apply_raw_diff_elastic, capture_snapshot, cleanup_worktree_path,
    diff_workspace_against_manifest, prepare_isolated_slot,
};
use crate::execution::ledger::advance_thread_ledger;

const MAX_ARTIFACT_TAIL_CHARS: usize = 3_000;

enum ResumeSource {
    Checkpoint,
    AfterChat,
    Rework {
        rollback_workspace: bool,
        rework_count: u32,
    },
}

impl RunEngine {
    /// Resume a workflow gate node that was reattached after daemon restart
    /// (when the original in-memory task & `oneshot` waiter are no longer present).
    pub async fn resume_reattached_dag_gate(
        self: &Arc<Self>,
        run_id: &str,
        node_id: &str,
        approved: bool,
        note: Option<&str>,
    ) -> Result<(), RpcError> {
        let rid = run_id.to_owned();
        let (run, workspace, mut all_nodes) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&rid)?;
                let thread = s.get_thread(&run.thread_id)?;
                let workspace = s.get_workspace(&thread.workspace_id)?;
                Ok((run, workspace, s.list_run_nodes_for_run(&rid)?))
            })
            .await
            .map_err(RpcError::from)?;
        let gate_index = all_nodes
            .iter()
            .position(|n| {
                n.id == node_id
                    && n.kind == NodeKind::Gate
                    && n.status == NodeStatus::WaitingApproval
            })
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::Conflict,
                    format!("gate node {node_id} is no longer waiting_approval in run {run_id}"),
                )
            })?;

        // A rejection only skips work and must remain possible after policy changes.
        let dag_def = if approved {
            Some(
                self.validated_resume_def(&run, &workspace, &all_nodes, None)
                    .await?,
            )
        } else {
            None
        };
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
        let nid_upd = node_id.to_owned();
        let node = self
            .store
            .run_write(move |s| {
                s.update_run_node(
                    &nid_upd,
                    next_node_status,
                    Some(&gate_output),
                    None,
                    None,
                    None,
                    None,
                )
            })
            .await
            .map_err(RpcError::from)?;
        all_nodes[gate_index] = node.clone();
        self.emit(PushEvent::RunNodeUpdated(node.clone()));

        // Persist Gate artifact for downstream nodes.
        self.persist_node_artifact(
            &run.id,
            &node.id,
            &node.node_key,
            1,
            if approved {
                NodeVerdict::Pass
            } else {
                NodeVerdict::Fail
            },
            if approved {
                "Gate approved"
            } else {
                "Gate rejected"
            },
            None,
            &[],
            "",
            "",
            Some(if approved { 0 } else { 1 }),
            None,
        )
        .await;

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
        let ws_id = workspace.id.clone();
        tokio::spawn(async move {
            let mut completed_keys: HashSet<String> = all_nodes
                .iter()
                .filter(|n| matches!(n.status, NodeStatus::Succeeded | NodeStatus::Skipped))
                .map(|n| n.node_key.clone())
                .collect();
            let remaining: Vec<RunNode> = all_nodes
                .iter()
                .filter(|n| n.status == NodeStatus::Pending)
                .cloned()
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
                    native_permission_map: HashMap::new(),
                    smart_risk_assist_map: HashMap::new(),
                    default_native_permission: None,
                    default_smart_risk_assist: None,
                    explicit_legacy_permission: false,
                    auto_verify: true,
                    verify_command: None,
                    dag_def,
                    cancel_rx: cancel_rx.clone(),
                    seed_diff_bytes: None,
                };
                engine
                    .execute_dag_nodes_with_completed(
                        &run_clone,
                        &all_nodes,
                        completed_keys,
                        &resume_ctx,
                        None,
                    )
                    .await
            };

            engine
                .finalize_resumed_dag_run(&run_clone, &cwd, outcome)
                .await;
        });
        Ok(())
    }

    /// M2.4 Checkpoint Resume (`workflow.resume_from_node`):
    /// Reuses completed upstream nodes and their persisted `NodeArtifact`s, resets `from_node_key`
    /// and its transitive dependents back to `Pending` (with optional `override_prompt`), and resumes
    /// execution in the workflow's checkpoint directory!
    pub async fn resume_workflow_from_node(
        self: &Arc<Self>,
        params: WorkflowResumeParams,
    ) -> Result<RunStartResult, RpcError> {
        self.resume_workflow(params, ResumeSource::Checkpoint).await
    }

    async fn resume_workflow(
        self: &Arc<Self>,
        params: WorkflowResumeParams,
        source: ResumeSource,
    ) -> Result<RunStartResult, RpcError> {
        let rid = params.run_id.clone();
        let (run, all_nodes, thread, workspace) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&rid)?;
                let nodes = s.list_run_nodes_for_run(&rid)?;
                let thread = s.get_thread(&run.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((run, nodes, thread, ws))
            })
            .await
            .map_err(RpcError::from)?;

        if run.shape != RunShape::Dag {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "workflow.resume_from_node requires a DAG workflow run",
            ));
        }

        if !all_nodes.iter().any(|n| n.node_key == params.from_node_key) {
            return Err(RpcError::new(
                ErrorCode::NotFound,
                format!(
                    "node '{}' not found in workflow run '{}'",
                    params.from_node_key, run.id
                ),
            ));
        }

        // Validate before resetting nodes, rolling back files, or changing chat/rework state.
        let dag_def = self
            .validated_resume_def(&run, &workspace, &all_nodes, Some(&params))
            .await?;
        if let ResumeSource::Rework {
            rollback_workspace,
            rework_count,
        } = source
        {
            let max_reworks = dag_def
                .nodes
                .iter()
                .find(|n| n.id == params.from_node_key)
                .and_then(|n| n.max_reworks)
                .unwrap_or(3);
            if rework_count >= max_reworks {
                return Err(RpcError::new(
                    ErrorCode::Conflict,
                    format!(
                        "rework limit ({max_reworks}) reached for node '{}'",
                        params.from_node_key
                    ),
                ));
            }

            // Automatically roll back workspace to pre-run snapshot so rework never builds on dirty remnants!
            if rollback_workspace && let Some(snap_id) = run.base_snapshot_id.clone() {
                let st = self.store.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    crate::execution::isolation::restore_snapshot(&st, &snap_id)
                })
                .await;
            }

            let rid_inc = params.run_id.clone();
            let _ = self
                .store
                .run_write(move |s| s.increment_workflow_rework(&rid_inc))
                .await;
        }

        // Compute transitive dependents of `from_node_key` so only the target and downstream steps re-run.
        let mut to_rerun: HashSet<String> = HashSet::new();
        to_rerun.insert(params.from_node_key.clone());
        loop {
            let mut added = false;
            for n in &all_nodes {
                if !to_rerun.contains(&n.node_key) && n.deps.iter().any(|d| to_rerun.contains(d)) {
                    to_rerun.insert(n.node_key.clone());
                    added = true;
                }
            }
            if !added {
                break;
            }
        }

        let from_key = params.from_node_key.clone();
        let override_prompt = params.override_prompt.clone();
        let rid_w = run.id.clone();
        let tid_w = run.thread_id.clone();
        let rerun_set = to_rerun.clone();

        let (updated_run, updated_nodes) = self
            .store
            .run_write(move |s| {
                if matches!(source, ResumeSource::AfterChat) {
                    s.set_workflow_borrowed_for_chat(&rid_w, false, None)?;
                }
                let mut refreshed = Vec::with_capacity(all_nodes.len());
                for node in &all_nodes {
                    if rerun_set.contains(&node.node_key) {
                        let ov = if node.node_key == from_key {
                            override_prompt.as_deref()
                        } else {
                            None
                        };
                        refreshed.push(s.reset_run_node_for_resume(&node.id, ov)?);
                    } else {
                        refreshed.push(node.clone());
                    }
                }
                let r = s.update_run_status(&rid_w, RunStatus::Running, None, None, None)?;
                let _ = s.set_thread_active_run(&tid_w, Some(&rid_w));
                Ok((r, refreshed))
            })
            .await
            .map_err(RpcError::from)?;

        self.emit(PushEvent::RunUpdated(updated_run.clone()));
        for n in &updated_nodes {
            self.emit(PushEvent::RunNodeUpdated(n.clone()));
        }

        let completed_keys: HashSet<String> = updated_nodes
            .iter()
            .filter(|n| !to_rerun.contains(&n.node_key) && n.status == NodeStatus::Succeeded)
            .map(|n| n.node_key.clone())
            .collect();

        // Reuse existing workflow worktree if one is still on disk; otherwise run in workspace root.
        let existing_wt = updated_nodes
            .iter()
            .filter_map(|n| n.worktree_path.as_deref())
            .map(PathBuf::from)
            .find(|p| p.is_dir());
        let exec_cwd = existing_wt.unwrap_or_else(|| PathBuf::from(&workspace.root_path));
        let orig_cwd = PathBuf::from(&workspace.root_path);

        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(updated_run.id.clone(), cancel_tx);

        let engine = Arc::clone(self);
        let run_bg = updated_run.clone();
        let nodes_bg = updated_nodes.clone();
        let ws_label = workspace.name.clone();
        let ws_id = thread.workspace_id.clone();

        tokio::spawn(async move {
            let ctx = super::RunExecutionContext {
                cwd: exec_cwd.clone(),
                workspace_label: ws_label,
                workspace_id: ws_id,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                reasoning_map: HashMap::new(),
                binding_map: HashMap::new(),
                native_permission_map: HashMap::new(),
                smart_risk_assist_map: HashMap::new(),
                default_native_permission: None,
                default_smart_risk_assist: None,
                explicit_legacy_permission: false,
                auto_verify: true,
                verify_command: None,
                dag_def: Some(dag_def),
                cancel_rx,
                seed_diff_bytes: None,
            };
            let outcome = engine
                .execute_dag_nodes_with_completed(&run_bg, &nodes_bg, completed_keys, &ctx, None)
                .await;
            engine
                .finalize_resumed_dag_run(&run_bg, &orig_cwd, outcome)
                .await;
        });

        Ok(RunStartResult {
            run: updated_run,
            nodes: updated_nodes,
        })
    }

    async fn finalize_resumed_dag_run(
        self: &Arc<Self>,
        run_clone: &Run,
        orig_cwd: &Path,
        outcome: Result<String, RpcError>,
    ) {
        let (terminal_kind, terminal_output, terminal_error, final_run) = match outcome {
            Ok(summary) => {
                let tid = run_clone.thread_id.clone();
                let rid = run_clone.id.clone();
                let primary = run_clone.primary_agent_id.clone();
                let summary_db = summary.clone();
                let (msg_opt, res) = self
                    .store
                    .run_write(move |s| {
                        let cas = s.transition_run_status_cas(
                            &rid,
                            &[
                                RunStatus::Queued,
                                RunStatus::Running,
                                RunStatus::WaitingApproval,
                            ],
                            RunStatus::Succeeded,
                            Some(&summary_db),
                            None,
                            None,
                        )?;
                        let msg_opt = if cas.is_applied() {
                            s.append_message(
                                &tid,
                                Some(&rid),
                                None,
                                MessageRole::Assistant,
                                primary.as_deref(),
                                &summary_db,
                            )
                            .ok()
                        } else {
                            None
                        };
                        Ok((msg_opt, cas.into_applied()))
                    })
                    .await
                    .map(|(m, u)| (m, Ok(u)))
                    .unwrap_or_else(|e| (None, Err(e)));
                if let Some(msg) = msg_opt {
                    self.emit(PushEvent::MessageCreated(msg));
                }
                if let Some(ledger) = advance_thread_ledger(
                    &self.store,
                    None,
                    &run_clone.thread_id,
                    &run_clone.id,
                    RunShape::Dag,
                    &run_clone.prompt,
                    &summary,
                    &[],
                    orig_cwd,
                )
                .await
                {
                    self.emit(PushEvent::ThreadLedgerUpdated(ledger));
                }
                (Some(AttentionKind::RunCompleted), summary, None, res)
            }
            Err(err) => {
                let rid = run_clone.id.clone();
                let detail = err.detail.clone();
                let res = self
                    .store
                    .run_write(move |s| {
                        let cas = s.transition_run_status_cas(
                            &rid,
                            &[
                                RunStatus::Queued,
                                RunStatus::Running,
                                RunStatus::WaitingApproval,
                            ],
                            RunStatus::Failed,
                            None,
                            Some("AGENT_EXECUTION_FAILED"),
                            Some(&detail),
                        )?;
                        Ok(cas.into_applied())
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
        if let Ok(Some(updated)) = final_run {
            self.emit(PushEvent::RunUpdated(updated.clone()));
            if let Some(kind) = terminal_kind {
                self.raise_terminal_activity_and_summarize(super::summary::TerminalActivityInput {
                    run: &updated,
                    kind,
                    primary_agent: updated.primary_agent_id.clone(),
                    primary_binding: None,
                    cwd: orig_cwd,
                    output_text: terminal_output,
                    changed_files: Vec::new(),
                    error_detail: terminal_error,
                });
            }
        }
        let tid_clear = run_clone.thread_id.clone();
        let rid_clear = run_clone.id.clone();
        let released = match self
            .store
            .run_write(move |s| s.clear_thread_active_run_if(&tid_clear, &rid_clear))
            .await
        {
            Ok(legato_db::CasOutcome::Applied(t)) => {
                self.emit(PushEvent::ThreadUpdated(t));
                true
            }
            _ => false,
        };
        self.active_cancels.lock().await.remove(&run_clone.id);
        if released
            || self
                .store
                .get_thread(&run_clone.thread_id)
                .ok()
                .is_some_and(|t| t.active_run_id.is_none())
        {
            self.drain_queued_asks_for_thread(&run_clone.thread_id)
                .await;
            self.drain_queued_notes_for_thread(&run_clone.thread_id)
                .await;
            self.drain_queued_thread_messages(&run_clone.thread_id)
                .await;
        }
    }

    async fn validated_resume_def(
        &self,
        run: &Run,
        workspace: &Workspace,
        nodes: &[RunNode],
        resume: Option<&WorkflowResumeParams>,
    ) -> Result<WorkflowDef, RpcError> {
        // An editable workflow record may no longer describe this run's graph.
        let cached = self.dag_defs.lock().await.get(&run.id).cloned();
        let def = if let Some(def) = cached {
            def
        } else {
            let rid = run.id.clone();
            let frozen = self
                .store
                .run_read(move |s| s.get_workflow_frozen_def(&rid))
                .await
                .map_err(RpcError::from)?
                .ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::WorkflowInvalid,
                        "Missing frozen workflow definition",
                    )
                })?;
            let mut def = WorkflowDef::from_yaml(&frozen.yaml_source)?;
            if def.compute_fingerprint() != frozen.frozen_fingerprint
                || def
                    .frozen_fingerprint
                    .as_ref()
                    .is_some_and(|fp| fp != &frozen.frozen_fingerprint)
            {
                return Err(RpcError::new(
                    ErrorCode::WorkflowInvalid,
                    "Frozen workflow fingerprint mismatch",
                ));
            }
            def.frozen_fingerprint = Some(frozen.frozen_fingerprint);
            def
        };
        let evaluator = crate::infra::PolicyEvaluator::new(self.store.clone());
        let validate = |workflow: &WorkflowDef| {
            let validation = crate::infra::validate_workflow_with_policy(
                workflow,
                &evaluator,
                Some(&workspace.id),
                Some(Path::new(&workspace.root_path)),
            );
            if validation.valid {
                return Ok(());
            }
            let errors = validation
                .issues
                .iter()
                .filter(|i| i.severity == legato_protocol::WorkflowIssueSeverity::Error);
            let code = errors
                .clone()
                .next()
                .map_or(ErrorCode::WorkflowInvalid, |i| i.code);
            let detail = errors
                .map(|i| i.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            Err(RpcError::new(code, detail))
        };
        validate(&def)?;

        // Command execution uses persisted input_text, including overrides from earlier resumes.
        // Check the effective input too, without modifying the frozen launch definition.
        let by_key: HashMap<_, _> = nodes.iter().map(|n| (n.node_key.as_str(), n)).collect();
        let mut effective = std::borrow::Cow::Borrowed(&def);
        for (index, step) in def.nodes.iter().enumerate() {
            let node = by_key
                .get(step.id.as_str())
                .filter(|n| {
                    n.kind == step.kind && n.deps == step.deps && nodes.len() == def.nodes.len()
                })
                .ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::WorkflowInvalid,
                        "Run nodes do not match the frozen workflow",
                    )
                })?;
            if step.kind == NodeKind::Command {
                let command = resume
                    .filter(|p| p.from_node_key == step.id)
                    .and_then(|p| p.override_prompt.as_deref())
                    .or(node.input_text.as_deref());
                if command != step.command.as_deref() {
                    effective.to_mut().nodes[index].command = command.map(str::to_owned);
                }
            }
        }
        if matches!(effective, std::borrow::Cow::Owned(_)) {
            validate(&effective)?;
        }
        Ok(def)
    }

    /// Rework an upstream DAG node with automatic workspace snapshot rollback and inline plan-comment injection.
    pub async fn rework_dag_node(
        self: &Arc<Self>,
        params: legato_protocol::RunDagReworkParams,
    ) -> Result<RunStartResult, RpcError> {
        let rid = params.run_id.clone();
        let (frozen, comments) = self
            .store
            .run_read(move |s| {
                let frozen = s.get_workflow_frozen_def(&rid)?;
                let comments = s.list_plan_comments(&rid, None)?;
                Ok((frozen, comments))
            })
            .await
            .map_err(RpcError::from)?;

        let mut feedback_parts: Vec<String> = Vec::new();
        if let Some(fb) = params
            .feedback
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            feedback_parts.push(format!("Rework feedback:\n{fb}"));
        }
        if !comments.is_empty() {
            let mut cmt_md = String::from("Inline Plan Review Comments:\n");
            for c in comments.iter().filter(|c| !c.resolved) {
                cmt_md.push_str(&format!(
                    "- Line {} (`{}`): {}\n",
                    c.line, c.quote, c.comment
                ));
            }
            feedback_parts.push(cmt_md);
        }

        self.resume_workflow(
            WorkflowResumeParams {
                run_id: params.run_id,
                from_node_key: params.target_node_key,
                override_prompt: if feedback_parts.is_empty() {
                    None
                } else {
                    Some(feedback_parts.join("\n\n"))
                },
            },
            ResumeSource::Rework {
                rollback_workspace: params.rollback_workspace,
                rework_count: frozen.map_or(0, |f| f.rework_count),
            },
        )
        .await
    }

    /// Borrow a paused/failed DAG run's workspace for normal Chat troubleshooting without losing DAG state.
    pub async fn borrow_dag_for_chat(
        self: &Arc<Self>,
        params: legato_protocol::RunDagBorrowParams,
    ) -> Result<legato_protocol::RunDagBorrowResult, RpcError> {
        let rid = params.run_id.clone();
        let (run, nodes) = self
            .store
            .run_read(move |s| Ok((s.get_run(&rid)?, s.list_run_nodes_for_run(&rid)?)))
            .await
            .map_err(RpcError::from)?;
        let paused_node_key = params.node_key.clone().or_else(|| {
            nodes
                .iter()
                .find(|n| matches!(n.status, NodeStatus::Failed | NodeStatus::WaitingApproval))
                .map(|n| n.node_key.clone())
        });
        let worktree_path = nodes
            .iter()
            .filter_map(|n| n.worktree_path.clone())
            .find(|p| Path::new(p).is_dir());

        let rid_w = run.id.clone();
        let tid_w = run.thread_id.clone();
        let pk_w = paused_node_key.clone();
        let updated_thread = self
            .store
            .run_write(move |s| {
                let _ = s.set_workflow_borrowed_for_chat(&rid_w, true, pk_w.as_deref());
                s.set_thread_active_run(&tid_w, None)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::ThreadUpdated(updated_thread));

        Ok(legato_protocol::RunDagBorrowResult {
            run_id: run.id,
            thread_id: run.thread_id,
            worktree_path,
            paused_node_key,
        })
    }

    /// Return from ad-hoc Chat troubleshooting and resume the borrowed DAG right from `from_node_key`.
    pub async fn resume_dag_after_chat(
        self: &Arc<Self>,
        params: legato_protocol::RunDagResumeAfterChatParams,
    ) -> Result<RunStartResult, RpcError> {
        self.resume_workflow(
            WorkflowResumeParams {
                run_id: params.run_id,
                from_node_key: params.from_node_key,
                override_prompt: params.note,
            },
            ResumeSource::AfterChat,
        )
        .await
    }

    /// Execute a DAG workflow's nodes in topological dependency order with real `NodeArtifact`
    /// data flow, topology-aware worktree isolation, bounded `on_fail` self-healing loops,
    /// and polymorphic `Discuss`/`Compare` nodes!
    pub(super) async fn execute_dag_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        self.execute_dag_nodes_with_completed(run, nodes, HashSet::new(), ctx, pre_snapshot)
            .await
    }

    async fn execute_dag_nodes_with_completed(
        self: &Arc<Self>,
        run: &Run,
        all_nodes: &[RunNode],
        mut completed: HashSet<String>,
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        let wf_nodes_by_key: HashMap<String, WorkflowNode> = ctx
            .dag_def
            .as_ref()
            .map(|def| {
                def.nodes
                    .iter()
                    .map(|wn| (wn.id.clone(), wn.clone()))
                    .collect()
            })
            .unwrap_or_default();

        let nodes_by_key: HashMap<String, RunNode> = all_nodes
            .iter()
            .map(|n| (n.node_key.clone(), n.clone()))
            .collect();

        let mut outputs: Vec<String> = Vec::new();
        let mut remaining_keys: Vec<String> = all_nodes
            .iter()
            .filter(|n| !completed.contains(&n.node_key))
            .map(|n| n.node_key.clone())
            .collect();
        let mut rejected_gate = false;
        let mut retry_counts: HashMap<String, u32> = HashMap::new();
        let mut attempt_counts: HashMap<String, u32> = HashMap::new();
        let mut retry_feedback: HashMap<String, String> = HashMap::new();
        let mut skipped_by_route: HashSet<String> = HashSet::new();

        // Persist workflow worktree anchor on nodes so checkpoint resume can reuse it.
        if ctx.cwd.is_dir() && run.isolation_mode == IsolationMode::WorktreeCow {
            let wt_str = ctx.cwd.display().to_string();
            for n in all_nodes {
                let nid = n.id.clone();
                let wt = wt_str.clone();
                let _ = self
                    .store
                    .run_write(move |s| s.update_run_node_worktree(&nid, &wt))
                    .await;
            }
        }

        while !remaining_keys.is_empty() {
            if *ctx.cancel_rx.borrow() || rejected_gate {
                for key in remaining_keys.drain(..) {
                    if let Some(node) = nodes_by_key.get(&key) {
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
                }
                break;
            }

            // Skip any nodes deselected by an upstream conditional route (`routes`).
            let mut next_remaining = Vec::with_capacity(remaining_keys.len());
            for key in remaining_keys {
                if skipped_by_route.contains(&key) {
                    if let Some(node) = nodes_by_key.get(&key) {
                        let nid = node.id.clone();
                        if let Ok(skipped) = self
                            .store
                            .run_write(move |s| {
                                s.update_run_node(
                                    &nid,
                                    NodeStatus::Skipped,
                                    Some("Skipped by conditional route"),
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
                } else {
                    next_remaining.push(key);
                }
            }
            remaining_keys = next_remaining;
            if remaining_keys.is_empty() {
                break;
            }

            // Select all nodes whose dependencies are satisfied according to their `WorkflowJoinPolicy`.
            let (ready_keys, pending_keys): (Vec<String>, Vec<String>) =
                remaining_keys.into_iter().partition(|k| {
                    let Some(node) = nodes_by_key.get(k) else {
                        return false;
                    };
                    if node.deps.is_empty() {
                        return true;
                    }
                    let join_policy = wf_nodes_by_key
                        .get(k)
                        .map(|wn| wn.join_policy)
                        .unwrap_or_default();
                    match join_policy {
                        legato_protocol::WorkflowJoinPolicy::AllSuccess => {
                            node.deps.iter().all(|d| completed.contains(d))
                        }
                        legato_protocol::WorkflowJoinPolicy::NoneFailedMinOneSuccess => {
                            let all_settled = node
                                .deps
                                .iter()
                                .all(|d| completed.contains(d) || skipped_by_route.contains(d));
                            let min_one = node.deps.iter().any(|d| completed.contains(d));
                            all_settled && min_one
                        }
                        legato_protocol::WorkflowJoinPolicy::AnySuccess => {
                            node.deps.iter().any(|d| completed.contains(d))
                        }
                    }
                });
            remaining_keys = pending_keys;

            if ready_keys.is_empty() {
                // If all remaining nodes depend solely on skipped branches, mark them Skipped cleanly.
                let only_skipped_waiters = remaining_keys.iter().all(|k| {
                    nodes_by_key.get(k).is_some_and(|n| {
                        n.deps
                            .iter()
                            .all(|d| completed.contains(d) || skipped_by_route.contains(d))
                    })
                });
                if only_skipped_waiters {
                    for key in remaining_keys.drain(..) {
                        skipped_by_route.insert(key.clone());
                        if let Some(node) = nodes_by_key.get(&key) {
                            let nid = node.id.clone();
                            if let Ok(skipped) = self
                                .store
                                .run_write(move |s| {
                                    s.update_run_node(
                                        &nid,
                                        NodeStatus::Skipped,
                                        Some("Upstream branch skipped"),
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
                    }
                    break;
                }
                return Err(RpcError::new(
                    ErrorCode::WorkflowCycleDetected,
                    "DAG execution stalled on unresolved dependencies",
                ));
            }

            // Evaluate optional conditional route hints from already-persisted upstream artifacts.
            for key in &ready_keys {
                if let Some(wn) = wf_nodes_by_key.get(key)
                    && !wn.routes.is_empty()
                {
                    let rid_art = run.id.clone();
                    let k_art = key.clone();
                    if let Ok(arts) = self
                        .store
                        .run_read(move |s| s.list_node_artifacts_for_run(&rid_art))
                        .await
                        && let Some(latest) = arts.iter().rev().find(|a| a.node_key == k_art)
                    {
                        for non_match in evaluate_unselected_route_targets(
                            &wn.routes,
                            &latest.summary_md,
                            latest.structured_json.as_deref(),
                        ) {
                            skipped_by_route.insert(non_match);
                        }
                    }
                }
            }

            // Topology-aware Worktree Isolation:
            // - Serial node (`ready_keys.len() == 1`): directly shares workflow worktree `ctx.cwd`
            //   so downstream steps see upstream edits with zero cloning overhead!
            // - Parallel write fan-out (`>= 2` write-capable Agent nodes ready together):
            //   each branch gets an isolated child worktree and elastically merges back at join!
            let parallel_agent_count = ready_keys
                .iter()
                .filter(|k| {
                    nodes_by_key
                        .get(*k)
                        .is_some_and(|n| n.kind == NodeKind::Agent)
                })
                .count();
            let isolate_parallel_writes = parallel_agent_count >= 2
                && run.isolation_mode == IsolationMode::WorktreeCow
                && ctx.cwd.is_dir();

            let mut handles = Vec::with_capacity(ready_keys.len());
            for key in ready_keys {
                let Some(mut node) = nodes_by_key.get(&key).cloned() else {
                    continue;
                };
                let attempt = {
                    let c = attempt_counts.entry(key.clone()).or_insert(0);
                    *c += 1;
                    *c
                };
                let extra_feedback = retry_feedback.remove(&key);
                let wf_node = wf_nodes_by_key.get(&key).cloned();

                let engine = Arc::clone(self);
                let run_c = run.clone();
                let ctx_c = ctx.clone();
                let snap_c = pre_snapshot.cloned();

                handles.push(tokio::spawn(async move {
                    // Load latest upstream NodeArtifacts for every `dep` in `node.deps`!
                    let upstream_context = engine
                        .build_upstream_artifacts_prompt(&run_c.id, &node.deps)
                        .await;
                    let base_input = node.input_text.clone().unwrap_or_default();
                    let mut enriched_input = base_input.clone();
                    if !upstream_context.is_empty() && node.kind != NodeKind::Command {
                        enriched_input = format!("{enriched_input}\n\n{upstream_context}");
                    }
                    if let Some(fb) = extra_feedback
                        && node.kind != NodeKind::Command
                    {
                        enriched_input = format!("{enriched_input}\n\n{fb}");
                    }
                    node.input_text = Some(enriched_input);

                    // Capture per-node pre-snapshot so we compute exact `changed_files` & `patch_id` for NodeArtifact!
                    let mut branch_ctx = ctx_c.clone();
                    let mut child_wt_path: Option<PathBuf> = None;
                    let mut node_pre_snap: Option<SnapshotManifest> = None;

                    if isolate_parallel_writes && node.kind == NodeKind::Agent {
                        let slot_id = format!("dag_{}_{}_{attempt}", run_c.id, node.node_key);
                        let home = engine.home_dir.clone();
                        let base_dir = ctx_c.cwd.clone();
                        let s_c = engine.store.clone();
                        let tid_c = run_c.thread_id.clone();
                        let rid_c = run_c.id.clone();
                        if let Some((wt_path, manifest)) = tokio::task::spawn_blocking(move || {
                            let lease = prepare_isolated_slot(&home, &base_dir, &slot_id).ok()?;
                            let (_sid, man) = capture_snapshot(
                                &s_c,
                                &lease.worktree_path,
                                &tid_c,
                                Some(&rid_c),
                                "pre_dag_branch",
                            )
                            .ok()?;
                            Some((lease.worktree_path, man))
                        })
                        .await
                        .ok()
                        .flatten()
                        {
                            branch_ctx.cwd = wt_path.clone();
                            child_wt_path = Some(wt_path);
                            node_pre_snap = Some(manifest);
                        }
                    } else if branch_ctx.cwd.is_dir() && node.kind == NodeKind::Agent {
                        let s_c = engine.store.clone();
                        let dir_c = branch_ctx.cwd.clone();
                        let tid_c = run_c.thread_id.clone();
                        let rid_c = run_c.id.clone();
                        node_pre_snap = tokio::task::spawn_blocking(move || {
                            capture_snapshot(&s_c, &dir_c, &tid_c, Some(&rid_c), "pre_dag_node")
                                .ok()
                                .map(|(_, m)| m)
                        })
                        .await
                        .ok()
                        .flatten();
                    }

                    match node.kind {
                        NodeKind::Agent => {
                            let eff_snap = node_pre_snap.as_ref().or(snap_c.as_ref());
                            let out = engine
                                .execute_agent_node(
                                    &run_c,
                                    &node,
                                    &branch_ctx,
                                    eff_snap,
                                    &node.label,
                                )
                                .await?;

                            let mut changed_files = Vec::new();
                            let mut patch_id = None;
                            let mut branch_diff_text: Option<String> = None;

                            if let Some(before) = node_pre_snap {
                                let s_d = engine.store.clone();
                                let dir_d = branch_ctx.cwd.clone();
                                if let Some(computed) = tokio::task::spawn_blocking(move || {
                                    diff_workspace_against_manifest(&s_d, &dir_d, &before).ok()
                                })
                                .await
                                .ok()
                                .flatten()
                                    && !computed.files_changed.is_empty()
                                {
                                    changed_files = computed
                                        .files_changed
                                        .iter()
                                        .map(|f| f.path.clone())
                                        .collect();
                                    branch_diff_text = Some(computed.diff_text.clone());
                                    let rid = run_c.id.clone();
                                    let nid = node.id.clone();
                                    let tid = run_c.thread_id.clone();
                                    let label = node.label.clone();
                                    let summary = format!(
                                        "{} (attempt {attempt}) · {} file(s)",
                                        node.label,
                                        computed.files_changed.len()
                                    );
                                    let dtxt = computed.diff_text;
                                    let fchg = computed.files_changed;
                                    if let Ok(p) = engine
                                        .store
                                        .run_write(move |s| {
                                            s.create_patch(
                                                &rid,
                                                Some(&nid),
                                                &tid,
                                                &label,
                                                &summary,
                                                None,
                                                None,
                                                None,
                                                &dtxt,
                                                &fchg,
                                            )
                                        })
                                        .await
                                    {
                                        patch_id = Some(p.id.clone());
                                        engine.emit(PushEvent::PatchUpdated(p));
                                    }
                                }
                            }

                            engine
                                .persist_node_artifact(
                                    &run_c.id,
                                    &node.id,
                                    &node.node_key,
                                    attempt,
                                    NodeVerdict::Pass,
                                    &out,
                                    patch_id.as_deref(),
                                    &changed_files,
                                    "",
                                    "",
                                    Some(0),
                                    None,
                                )
                                .await;

                            Ok::<_, RpcError>(DagNodeStepOutcome {
                                key,
                                section: format!("## {}\n\n{out}", node.label),
                                gate_rejected: false,
                                failed_command: None,
                                child_wt_path,
                                branch_diff_text,
                            })
                        }
                        NodeKind::Command => {
                            let cmd_out = engine
                                .execute_command_node_detailed(
                                    &run_c,
                                    &node,
                                    &branch_ctx,
                                    &ctx_c.cwd,
                                )
                                .await?;
                            let verdict = if cmd_out.success {
                                NodeVerdict::Pass
                            } else {
                                NodeVerdict::Fail
                            };
                            let artifact = engine
                                .persist_node_artifact(
                                    &run_c.id,
                                    &node.id,
                                    &node.node_key,
                                    attempt,
                                    verdict,
                                    &format!(
                                        "Command `{}` exited with status {}",
                                        base_input.trim(),
                                        cmd_out.exit_code
                                    ),
                                    None,
                                    &[],
                                    &tail_chars(&cmd_out.stdout, MAX_ARTIFACT_TAIL_CHARS),
                                    &tail_chars(&cmd_out.stderr, MAX_ARTIFACT_TAIL_CHARS),
                                    Some(cmd_out.exit_code),
                                    None,
                                )
                                .await;

                            if cmd_out.success {
                                Ok(DagNodeStepOutcome {
                                    key,
                                    section: format!(
                                        "## {} (Command)\n\n```\n{}\n```",
                                        node.label, cmd_out.combined
                                    ),
                                    gate_rejected: false,
                                    failed_command: None,
                                    child_wt_path: None,
                                    branch_diff_text: None,
                                })
                            } else {
                                Ok(DagNodeStepOutcome {
                                    key,
                                    section: format!(
                                        "## {} (Command Failed · exit {})\n\n```\n{}\n```",
                                        node.label, cmd_out.exit_code, cmd_out.combined
                                    ),
                                    gate_rejected: false,
                                    failed_command: Some(FailedCommandInfo {
                                        node: node.clone(),
                                        command: base_input,
                                        exit_code: cmd_out.exit_code,
                                        stdout_tail: tail_chars(
                                            &cmd_out.stdout,
                                            MAX_ARTIFACT_TAIL_CHARS,
                                        ),
                                        stderr_tail: tail_chars(
                                            &cmd_out.stderr,
                                            MAX_ARTIFACT_TAIL_CHARS,
                                        ),
                                        artifact_id: artifact.map(|a| a.id),
                                        retry_policy: wf_node.and_then(|wn| wn.on_fail),
                                    }),
                                    child_wt_path: None,
                                    branch_diff_text: None,
                                })
                            }
                        }
                        NodeKind::Gate => {
                            let approved = engine
                                .execute_gate_node(
                                    &run_c,
                                    &node,
                                    &branch_ctx.workspace_label,
                                    branch_ctx.cancel_rx.clone(),
                                )
                                .await?;
                            engine
                                .persist_node_artifact(
                                    &run_c.id,
                                    &node.id,
                                    &node.node_key,
                                    attempt,
                                    if approved {
                                        NodeVerdict::Pass
                                    } else {
                                        NodeVerdict::Fail
                                    },
                                    if approved {
                                        "Approved by reviewer."
                                    } else {
                                        "Rejected by reviewer."
                                    },
                                    None,
                                    &[],
                                    "",
                                    "",
                                    Some(if approved { 0 } else { 1 }),
                                    None,
                                )
                                .await;
                            if approved {
                                Ok(DagNodeStepOutcome {
                                    key,
                                    section: format!("## {} (Gate)\n\nApproved.", node.label),
                                    gate_rejected: false,
                                    failed_command: None,
                                    child_wt_path: None,
                                    branch_diff_text: None,
                                })
                            } else {
                                Ok(DagNodeStepOutcome {
                                    key,
                                    section: format!(
                                        "## {} (Gate)\n\nRejected by reviewer.",
                                        node.label
                                    ),
                                    gate_rejected: true,
                                    failed_command: None,
                                    child_wt_path: None,
                                    branch_diff_text: None,
                                })
                            }
                        }
                        NodeKind::Discuss => {
                            // Polymorphic Discuss node inside DAG: runs real DiscussionRoomEngine!
                            let participant_ids = wf_node
                                .as_ref()
                                .map(|wn| wn.participants.clone())
                                .filter(|p| !p.is_empty())
                                .unwrap_or_else(|| {
                                    let primary = node
                                        .agent_id
                                        .clone()
                                        .or_else(|| run_c.primary_agent_id.clone())
                                        .unwrap_or_else(|| "claude".to_owned());
                                    let avail = engine.available_agent_ids();
                                    let second = avail
                                        .into_iter()
                                        .find(|a| a != &primary)
                                        .unwrap_or_else(|| primary.clone());
                                    if second == primary {
                                        vec![primary]
                                    } else {
                                        vec![primary, second]
                                    }
                                });
                            let synthetic_nodes: Vec<RunNode> = participant_ids
                                .iter()
                                .enumerate()
                                .map(|(idx, aid)| {
                                    let mut sn = node.clone();
                                    sn.node_key = format!("{}_p{}", node.node_key, idx + 1);
                                    sn.agent_id = Some(aid.clone());
                                    sn
                                })
                                .collect();
                            let mut sub_run = run_c.clone();
                            sub_run.prompt = node
                                .input_text
                                .clone()
                                .unwrap_or_else(|| run_c.prompt.clone());
                            let summary = engine
                                .execute_discussion_room(
                                    &sub_run,
                                    &synthetic_nodes,
                                    &branch_ctx,
                                    snap_c.as_ref(),
                                )
                                .await?;
                            let nid_d = node.id.clone();
                            let sum_db = summary.clone();
                            if let Ok(done) = engine
                                .store
                                .run_write(move |s| {
                                    s.update_run_node(
                                        &nid_d,
                                        NodeStatus::Succeeded,
                                        Some(&sum_db),
                                        Some(0),
                                        None,
                                        None,
                                        None,
                                    )
                                })
                                .await
                            {
                                engine.emit(PushEvent::RunNodeUpdated(done));
                            }
                            engine
                                .persist_node_artifact(
                                    &run_c.id,
                                    &node.id,
                                    &node.node_key,
                                    attempt,
                                    NodeVerdict::Pass,
                                    &summary,
                                    None,
                                    &[],
                                    "",
                                    "",
                                    Some(0),
                                    None,
                                )
                                .await;
                            Ok(DagNodeStepOutcome {
                                key,
                                section: format!("## {} (Discuss)\n\n{summary}", node.label),
                                gate_rejected: false,
                                failed_command: None,
                                child_wt_path: None,
                                branch_diff_text: None,
                            })
                        }
                        NodeKind::Compare => {
                            // Polymorphic Compare node inside DAG: runs participant candidates in parallel & summarizes!
                            let participant_ids = wf_node
                                .as_ref()
                                .map(|wn| wn.participants.clone())
                                .filter(|p| !p.is_empty())
                                .unwrap_or_else(|| {
                                    vec![
                                        node.agent_id
                                            .clone()
                                            .or_else(|| run_c.primary_agent_id.clone())
                                            .unwrap_or_else(|| "claude".to_owned()),
                                    ]
                                });
                            let mut cand_outputs = Vec::new();
                            for (idx, aid) in participant_ids.iter().enumerate() {
                                let mut cand_node = node.clone();
                                cand_node.agent_id = Some(aid.clone());
                                cand_node.label = format!("{} · Candidate {}", node.label, idx + 1);
                                let out = engine
                                    .execute_agent_node(
                                        &run_c,
                                        &cand_node,
                                        &branch_ctx,
                                        snap_c.as_ref(),
                                        &cand_node.label,
                                    )
                                    .await?;
                                cand_outputs.push(format!("### {}\n{out}", cand_node.label));
                            }
                            let combined = cand_outputs.join("\n\n---\n\n");
                            engine
                                .persist_node_artifact(
                                    &run_c.id,
                                    &node.id,
                                    &node.node_key,
                                    attempt,
                                    NodeVerdict::Pass,
                                    &combined,
                                    None,
                                    &[],
                                    "",
                                    "",
                                    Some(0),
                                    None,
                                )
                                .await;
                            Ok(DagNodeStepOutcome {
                                key,
                                section: format!("## {} (Compare)\n\n{combined}", node.label),
                                gate_rejected: false,
                                failed_command: None,
                                child_wt_path: None,
                                branch_diff_text: None,
                            })
                        }
                    }
                }));
            }

            let mut layer_results = Vec::with_capacity(handles.len());
            for handle in handles {
                let res = handle
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                layer_results.push(res);
            }

            // Merge parallel branch diffs back into the shared workflow worktree cleanly.
            // Never swallow merge conflicts — keep conflicting branch worktree intact and fail explicitly.
            for res in &layer_results {
                if let Some(ref diff_text) = res.branch_diff_text
                    && res.child_wt_path.is_some()
                    && !diff_text.trim().is_empty()
                {
                    let base = ctx.cwd.clone();
                    let diff_owned = diff_text.clone();
                    let store = self.store.clone();
                    let thread_id = run.thread_id.clone();
                    let run_id = run.id.clone();
                    let merge_res = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::patch_apply::enforce_diff_policy(
                            &store,
                            &thread_id,
                            &run_id,
                            &base,
                            diff_owned.as_bytes(),
                        )?;
                        apply_raw_diff_elastic("dag_branch_merge", diff_owned.as_bytes(), &base)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
                    if let Err(err) = merge_res {
                        return Err(RpcError::new(
                            ErrorCode::PatchApplyConflict,
                            format!(
                                "parallel workflow branch '{}' failed to merge cleanly (branch worktree preserved at {}): {}",
                                res.key,
                                res.child_wt_path
                                    .as_deref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default(),
                                err.detail
                            ),
                        ));
                    }
                }
                if let Some(ref wt_path) = res.child_wt_path {
                    let repo = ctx.cwd.clone();
                    let wt = wt_path.clone();
                    let _ = tokio::task::spawn_blocking(move || cleanup_worktree_path(&repo, &wt))
                        .await;
                }
            }

            // Process results and handle bounded `on_fail` self-healing loops!
            for res in layer_results {
                if let Some(failed) = res.failed_command {
                    let Some(policy) = failed.retry_policy.clone() else {
                        self.escalate_command_failure_to_inbox(run, &failed, 0, 0)
                            .await;
                        return Err(RpcError::new(
                            ErrorCode::AgentExecutionFailed,
                            format!(
                                "command node '{}' exited with status {}",
                                failed.node.node_key, failed.exit_code
                            ),
                        ));
                    };

                    let used = retry_counts
                        .get(&failed.node.node_key)
                        .copied()
                        .unwrap_or(0);
                    let max_retries = policy.max_retries.clamp(1, 5);
                    if used >= max_retries || !nodes_by_key.contains_key(&policy.target_node_key) {
                        self.escalate_command_failure_to_inbox(run, &failed, used, max_retries)
                            .await;
                        return Err(RpcError::new(
                            ErrorCode::AgentExecutionFailed,
                            format!(
                                "command node '{}' still failing after {used}/{max_retries} self-heal retries (exit {})",
                                failed.node.node_key, failed.exit_code
                            ),
                        ));
                    }

                    // Trigger bounded self-healing loop!
                    let next_retry = used + 1;
                    retry_counts.insert(failed.node.node_key.clone(), next_retry);
                    outputs.push(format!(
                        "{}\n\n> Auto self-heal ({next_retry}/{max_retries}): routing real stderr back to `{}`.",
                        res.section, policy.target_node_key
                    ));

                    let feedback_block = format!(
                        "## Self-Heal Feedback (Attempt {next_retry}/{max_retries} from `{}`)\n\
                         Command: `{}`\n\
                         Exit code: {}\n\
                         Artifact ID: `{}`\n\
                         ### Real stderr\n```\n{}\n```\n\
                         ### Real stdout\n```\n{}\n```\n\
                         Fix the root cause directly in the workspace so `{}` passes on re-verification.",
                        failed.node.node_key,
                        failed.command.trim(),
                        failed.exit_code,
                        failed.artifact_id.as_deref().unwrap_or("none"),
                        failed.stderr_tail,
                        failed.stdout_tail,
                        failed.node.node_key
                    );
                    retry_feedback.insert(policy.target_node_key.clone(), feedback_block);

                    // Re-queue `target_node_key` AND `failed.node.node_key` (plus any nodes in between).
                    let mut reopen: HashSet<String> = HashSet::new();
                    reopen.insert(policy.target_node_key.clone());
                    reopen.insert(failed.node.node_key.clone());
                    for k in &reopen {
                        completed.remove(k);
                        if !remaining_keys.contains(k) {
                            remaining_keys.push(k.clone());
                        }
                        if let Some(rn) = nodes_by_key.get(k) {
                            let rn_id = rn.id.clone();
                            if let Ok(reset) = self
                                .store
                                .run_write(move |s| s.reset_run_node_for_resume(&rn_id, None))
                                .await
                            {
                                self.emit(PushEvent::RunNodeUpdated(reset));
                            }
                        }
                    }
                    continue;
                }

                completed.insert(res.key);
                outputs.push(res.section);
                if res.gate_rejected {
                    rejected_gate = true;
                }
            }
        }

        Ok(outputs.join("\n\n"))
    }

    async fn build_upstream_artifacts_prompt(&self, run_id: &str, deps: &[String]) -> String {
        if deps.is_empty() {
            return String::new();
        }
        let mut sections = Vec::new();
        for dep in deps {
            let rid = run_id.to_owned();
            let key = dep.clone();
            if let Ok(Some(art)) = self
                .store
                .run_read(move |s| s.latest_node_artifact_by_key(&rid, &key))
                .await
            {
                let mut block = format!(
                    "### Upstream Node `{}` (artifact_id=`{}`, attempt={}, verdict={:?})\n",
                    art.node_key, art.id, art.attempt, art.verdict
                );
                if let Some(code) = art.exit_code {
                    block.push_str(&format!("- exit_code: {code}\n"));
                }
                if let Some(ref pid) = art.patch_id {
                    block.push_str(&format!("- patch_id: `{pid}`\n"));
                }
                if !art.changed_files.is_empty() {
                    block.push_str(&format!(
                        "- changed_files: {}\n",
                        art.changed_files.join(", ")
                    ));
                }
                if !art.summary_md.trim().is_empty() {
                    let excerpt: String = art.summary_md.chars().take(1200).collect();
                    block.push_str(&format!("- summary:\n{excerpt}\n"));
                }
                if !art.stdout_tail.trim().is_empty() {
                    block.push_str(&format!(
                        "- stdout_tail:\n```\n{}\n```\n",
                        tail_chars(&art.stdout_tail, 800)
                    ));
                }
                if !art.stderr_tail.trim().is_empty() {
                    block.push_str(&format!(
                        "- stderr_tail:\n```\n{}\n```\n",
                        tail_chars(&art.stderr_tail, 800)
                    ));
                }
                sections.push(block);
            }
        }
        if sections.is_empty() {
            String::new()
        } else {
            format!(
                "## Upstream Node Artifacts (Structured Data Flow — call `legato_read_artifact` if you need full output)\n\n{}",
                sections.join("\n")
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn persist_node_artifact(
        &self,
        run_id: &str,
        node_id: &str,
        node_key: &str,
        attempt: u32,
        verdict: NodeVerdict,
        summary_md: &str,
        patch_id: Option<&str>,
        changed_files: &[String],
        stdout_tail: &str,
        stderr_tail: &str,
        exit_code: Option<i32>,
        structured_json: Option<&str>,
    ) -> Option<NodeArtifact> {
        let rid = run_id.to_owned();
        let nid = node_id.to_owned();
        let nkey = node_key.to_owned();
        let sum = summary_md.to_owned();
        let pid = patch_id.map(str::to_owned);
        let files = changed_files.to_vec();
        let out_t = stdout_tail.to_owned();
        let err_t = stderr_tail.to_owned();
        let sjson = structured_json.map(str::to_owned);
        if let Ok(art) = self
            .store
            .run_write(move |s| {
                s.create_node_artifact(
                    &rid,
                    &nid,
                    &nkey,
                    attempt,
                    verdict,
                    &sum,
                    pid.as_deref(),
                    None,
                    &files,
                    &out_t,
                    &err_t,
                    exit_code,
                    sjson.as_deref(),
                )
            })
            .await
        {
            self.emit(PushEvent::NodeArtifactCreated(art.clone()));
            Some(art)
        } else {
            None
        }
    }

    async fn escalate_command_failure_to_inbox(
        &self,
        run: &Run,
        failed: &FailedCommandInfo,
        used: u32,
        max_retries: u32,
    ) {
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        // Emit as non-blocking `RunFailed` activity alert (NOT a blocking `Question` with zero live waiter).
        let _ = self.attention.raise(NewAttentionItem {
            kind: AttentionKind::RunFailed,
            workspace_id: ws_id,
            workspace_name: ws_name,
            thread_id: run.thread_id.clone(),
            thread_title: thr_title,
            run_id: Some(run.id.clone()),
            node_id: Some(failed.node.id.clone()),
            agent_id: run.primary_agent_id.clone(),
            slot_key: None,
            slot_label: None,
            group_key: Some(run.id.clone()),
            title: format!("工作流验证步骤「{}」失败", failed.node.label),
            question: format!(
                "命令 `{}` 在自愈重试 {used}/{max_retries} 次后仍失败（exit {}），可回到原会话查看错误并从断点续跑。",
                failed.command.trim(),
                failed.exit_code
            ),
            consequence: "修复问题后可点击该步骤的「从此处断点续跑」，无需重跑上游已完成节点。".to_owned(),
            evidence_json: serde_json::json!({
                "kind": "workflow_retry_exhausted",
                "node_key": failed.node.node_key,
                "command": failed.command,
                "exit_code": failed.exit_code,
                "stderr_tail": failed.stderr_tail,
                "artifact_id": failed.artifact_id,
            })
            .to_string(),
            options: Vec::new(),
            original_input: run.prompt.clone(),
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: Some(failed.node.id.clone()),
        });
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

struct FailedCommandInfo {
    node: RunNode,
    command: String,
    exit_code: i32,
    stdout_tail: String,
    stderr_tail: String,
    artifact_id: Option<String>,
    retry_policy: Option<legato_protocol::WorkflowRetryPolicy>,
}

struct DagNodeStepOutcome {
    key: String,
    section: String,
    gate_rejected: bool,
    failed_command: Option<FailedCommandInfo>,
    child_wt_path: Option<PathBuf>,
    branch_diff_text: Option<String>,
}

fn tail_chars(s: &str, max_chars: usize) -> String {
    let total = s.chars().count();
    if total <= max_chars {
        s.to_owned()
    } else {
        s.chars().skip(total - max_chars).collect()
    }
}

/// Evaluate conditional route edges declared on a completed DAG node.
/// Returns downstream target node IDs that did NOT match and should be skipped so stale
/// branch artifacts never pollute downstream joins.
fn evaluate_unselected_route_targets(
    routes: &[legato_protocol::WorkflowRouteCondition],
    summary_md: &str,
    structured_json: Option<&str>,
) -> Vec<String> {
    if routes.is_empty() {
        return Vec::new();
    }
    let parsed_json =
        structured_json.and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
    let mut matched_targets = HashSet::new();
    for cond in routes {
        let matched = if let Some(ptr) = cond.json_pointer.as_deref() {
            parsed_json
                .as_ref()
                .and_then(|v| v.pointer(ptr))
                .is_some_and(|val| {
                    let actual = match val {
                        serde_json::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    cond.equals
                        .as_deref()
                        .map_or(!actual.is_empty(), |exp| actual.eq_ignore_ascii_case(exp))
                })
        } else if let Some(key) = cond.route_key.as_deref() {
            summary_md.to_lowercase().contains(&key.to_lowercase())
                || parsed_json
                    .as_ref()
                    .and_then(|v| v.get("route"))
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|r| r.eq_ignore_ascii_case(key))
        } else {
            true
        };
        if matched {
            matched_targets.insert(cond.target_node_id.clone());
        }
    }
    // If at least one route matched, skip all non-matching targets; otherwise keep all (safe fallback).
    if matched_targets.is_empty() {
        return Vec::new();
    }
    routes
        .iter()
        .map(|r| r.target_node_id.clone())
        .filter(|t| !matched_targets.contains(t))
        .collect()
}
