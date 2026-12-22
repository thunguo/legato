pub(super) mod workspace;

use std::path::PathBuf;
use std::sync::Arc;

use legato_protocol::{
    AttentionKind, ErrorCode, IsolationMode, MessageRole, NodeStatus, PushEvent, RpcError, Run,
    RunNode, RunShape, RunStatus, WorktreeLeaseStatus,
};

use super::RunEngine;
use crate::execution::isolation::{SnapshotManifest, WorktreeLease, diff_workspace_against_manifest};
use crate::execution::ledger::{advance_thread_ledger, enrich_thread_ledger_in_place};

fn resumed_output(node: &RunNode, resuming: bool) -> Option<Result<String, RpcError>> {
    if !resuming || node.status == NodeStatus::Pending {
        return None;
    }
    Some(match node.status {
        NodeStatus::Succeeded | NodeStatus::Skipped => Ok(node.output_md.clone()),
        _ => Err(RpcError::new(
            ErrorCode::Conflict,
            format!("node {} cannot resume from {:?}", node.node_key, node.status),
        )),
    })
}

impl RunEngine {
    /// All worker launches, including workflow and compare continuations, use the same
    /// admission queue and keep the returned permits through finalization.
    pub(super) async fn start_queued_worker(
        &self,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
    ) -> Option<super::resource_guard::RunConcurrencyPermits> {
        let Some(permits) = self.acquire_run_permits(run, nodes, ctx).await else {
            self.unregister_worker(&run.id).await;
            return None;
        };

        // L0 BudgetGuard check: strictly separates SubscriptionIncluded (never halted) vs MeteredApi.
        let (billing_kind, provider_id) = ctx
            .binding_map
            .values()
            .find_map(|b| match b.as_ref() {
                Some(legato_protocol::AgentBinding::LegatoGateway { target_id, .. }) => Some((
                    legato_protocol::BillingKind::MeteredApi,
                    Some(target_id.clone()),
                )),
                _ => None,
            })
            .unwrap_or((legato_protocol::BillingKind::SubscriptionIncluded, None));
        if let Err(budget_err) = self
            .budget_guard
            .check_before_run(
                Some(&ctx.workspace_id),
                &ctx.workspace_label,
                provider_id.as_deref(),
                &run.thread_id,
                &ctx.workspace_label,
                Some(&run.id),
                billing_kind,
            )
            .await
        {
            self.fail_queued_worker(run, budget_err.detail).await;
            return None;
        }

        let Ok(_admission) = self.admission().await else {
            self.unregister_worker(&run.id).await;
            return None;
        };
        let rid = run.id.clone();
        let epoch = permits.epoch;
        match self.store.run_write(move |s| s.start_queued_run(&rid, epoch)).await {
            Ok(Some(running)) => {
                self.emit(PushEvent::RunUpdated(running));
                Some(permits)
            }
            Ok(None) => {
                self.unregister_worker(&run.id).await;
                None
            }
            Err(err) => {
                self.fail_queued_worker(run, err.to_string()).await;
                None
            }
        }
    }

    pub(super) async fn fail_queued_worker(&self, run: &Run, detail: String) {
        let rid = run.id.clone();
        if let Ok(legato_db::CasOutcome::Applied(failed)) = self
            .store
            .run_write(move |s| {
                s.transition_run_status_cas(
                    &rid,
                    &[RunStatus::Queued],
                    RunStatus::Failed,
                    None,
                    Some("CONFLICT"),
                    Some(&detail),
                )
            })
            .await
        {
            self.emit(PushEvent::RunUpdated(failed));
            let tid = run.thread_id.clone();
            let rid = run.id.clone();
            if let Ok(legato_db::CasOutcome::Applied(thread)) = self
                .store
                .run_write(move |s| s.clear_thread_active_run_if(&tid, &rid))
                .await
            {
                self.emit(PushEvent::ThreadUpdated(thread));
            }
        }
        self.unregister_worker(&run.id).await;
    }

    pub(super) async fn execute_run_task(
        self: Arc<Self>,
        run: Run,
        nodes: Vec<RunNode>,
        ctx: super::RunExecutionContext,
    ) {
        let Some(_concurrency_permits) = self.start_queued_worker(&run, &nodes, &ctx).await else {
            return;
        };

        let orig_cwd = ctx.cwd.clone();
        // Prepare isolation workspace (WorktreeCoW or DirectSnapshot) + pre-run atomic snapshot.
        let (exec_cwd, worktree_lease, pre_snapshot, seed_result) = self
            .prepare_execution_workspace(&run, &nodes, &ctx)
            .await;
        let exec_ctx = super::RunExecutionContext {
            cwd: exec_cwd.clone(),
            ..ctx
        };

        if self.is_interrupting() {
            self.unregister_worker(&run.id).await;
            return;
        }
        let outcome: Result<String, RpcError> = if let Err(error) = seed_result {
            Err(error)
        } else {
            match run.shape {
                RunShape::Single => {
                    if let Some(node) = nodes.first() {
                        if let Some(output) = resumed_output(node, exec_ctx.resuming) {
                            output
                        } else {
                            self.execute_agent_node(
                                &run,
                                node,
                                &exec_ctx,
                                pre_snapshot.as_ref(),
                                "Primary Answer",
                            )
                            .await
                        }
                    } else {
                        Err(RpcError::new(
                            ErrorCode::InternalError,
                            "single run missing node",
                        ))
                    }
                }
                RunShape::Compare => {
                    self.execute_parallel_nodes(&run, &nodes, &exec_ctx, pre_snapshot.as_ref())
                        .await
                }
                RunShape::Discuss => {
                    self.execute_discussion_room(&run, &nodes, &exec_ctx, pre_snapshot.as_ref())
                        .await
                }
                RunShape::Dag => {
                    self.execute_dag_nodes(&run, &nodes, &exec_ctx, pre_snapshot.as_ref())
                        .await
                }
            }
        };

        if self.defer_finalization(&outcome) {
            self.unregister_worker(&run.id).await;
            return;
        }

        // Capture post-run Patch if workspace files changed relative to pre-run snapshot.
        let mut changed_files_summary: Vec<String> = Vec::new();
        if let Some(before) = pre_snapshot {
            let store_diff = self.store.clone();
            let dir_diff = exec_cwd.clone();
            let computed_opt = tokio::task::spawn_blocking(move || {
                diff_workspace_against_manifest(&store_diff, &dir_diff, &before).ok()
            })
            .await
            .ok()
            .flatten();
            if let Some(computed) = computed_opt
                && !self.is_interrupting()
                && !computed.files_changed.is_empty()
            {
                changed_files_summary = computed
                    .files_changed
                    .iter()
                    .map(|f| format!("{} (+{} / -{})", f.path, f.additions, f.deletions))
                    .collect();
                let title: String = run.prompt.chars().take(60).collect();
                let summary = format!("{} file(s) changed", computed.files_changed.len());
                let base_ref = worktree_lease.as_ref().and_then(|l| l.base_ref.clone());
                let wt_str = worktree_lease
                    .as_ref()
                    .map(|l| l.worktree_path.display().to_string());
                let rid = run.id.clone();
                let last_nid = nodes.last().map(|n| n.id.clone());
                let tid = run.thread_id.clone();
                let diff_text = computed.diff_text;
                let files_changed = computed.files_changed;
                if let Ok(patch) = self
                    .store
                    .run_write(move |s| {
                        s.create_patch(
                            &rid,
                            last_nid.as_deref(),
                            &tid,
                            &title,
                            &summary,
                            base_ref.as_deref(),
                            None,
                            wt_str.as_deref(),
                            &diff_text,
                            &files_changed,
                        )
                    })
                    .await
                {
                    self.emit(PushEvent::PatchUpdated(patch));
                }
            }
        }

        if self.is_interrupting() {
            self.unregister_worker(&run.id).await;
            return;
        }

        let mut terminal_kind: Option<AttentionKind> = None;
        let mut terminal_output = String::new();
        let mut terminal_error: Option<String> = None;

        let final_run = match outcome {
            Ok(summary) => {
                let status = if *exec_ctx.cancel_rx.borrow() {
                    RunStatus::Cancelled
                } else {
                    RunStatus::Succeeded
                };
                if status == RunStatus::Succeeded {
                    terminal_kind = Some(AttentionKind::RunCompleted);
                    terminal_output = summary.clone();
                }
                let tid = run.thread_id.clone();
                let rid = run.id.clone();
                let primary_agent = run.primary_agent_id.clone();
                let run_shape = run.shape;
                let node_count = nodes.len();
                let (msg_opt, updated_run) = self
                    .store
                    .run_write(move |s| {
                        let cas = s.transition_run_status_cas(
                            &rid,
                            &[
                                RunStatus::Queued,
                                RunStatus::Running,
                                RunStatus::WaitingApproval,
                            ],
                            status,
                            Some(&summary),
                            None,
                            None,
                        )?;
                        let msg_opt = if cas.is_applied() && status == RunStatus::Succeeded {
                            if run_shape == RunShape::Compare {
                                // Never dump raw unchosen Compare candidate bodies into main `messages`
                                // (prevents context pollution when candidates are discarded).
                                // Emit a clean tagged placeholder anchor instead.
                                let placeholder = format!(
                                    "已完成 {node_count} 个并行候选方案，请在对比矩阵中验货、采纳、混选或融合。"
                                );
                                s.append_tagged_message(
                                    &tid,
                                    Some(&rid),
                                    None,
                                    MessageRole::Assistant,
                                    None,
                                    &placeholder,
                                    Some("compare_pending"),
                                )
                                .ok()
                            } else {
                                s.append_message(
                                    &tid,
                                    Some(&rid),
                                    None,
                                    MessageRole::Assistant,
                                    primary_agent.as_deref(),
                                    &summary,
                                )
                                .ok()
                            }
                        } else {
                            None
                        };
                        Ok((msg_opt, cas.into_applied()))
                    })
                    .await
                    .map(|(m, u)| (m, Ok(u)))
                    .unwrap_or_else(|e| (None, Err(e)));
                if let Some(msg) = msg_opt
                    && matches!(updated_run, Ok(Some(_)))
                {
                    self.emit(PushEvent::MessageCreated(msg));
                }
                // Advance Layer 1 ThreadLedger cleanly and synchronously via the instant
                // deterministic fast path so run completion & `active_run_id` release NEVER block
                // on an outbound SmallModel HTTP call (W0-4).
                if matches!(updated_run, Ok(Some(_)))
                    && status == RunStatus::Succeeded
                    && matches!(run.shape, RunShape::Single | RunShape::Dag)
                    && let Some(ledger) = advance_thread_ledger(
                        &self.store,
                        None,
                        &run.thread_id,
                        &run.id,
                        run.shape,
                        &run.prompt,
                        &terminal_output,
                        &changed_files_summary,
                        &orig_cwd,
                    )
                    .await
                {
                    // Sync main binding's ledger_rev for the primary agent so A->A doesn't self-delta,
                    // while A->B->A accurately sees the ledger advance!
                    if let Some(aid) = run.primary_agent_id.as_deref() {
                        let tid_b = run.thread_id.clone();
                        let aid_b = aid.to_owned();
                        let new_rev = ledger.rev;
                        let _ = self
                            .store
                            .run_write(move |s| {
                                if let Some((sid, meta, _)) = s.get_scoped_native_binding(
                                    &tid_b,
                                    legato_protocol::BindingScopeKind::Main,
                                    "",
                                    &aid_b,
                                )? {
                                    s.upsert_scoped_native_binding(
                                        &tid_b,
                                        legato_protocol::BindingScopeKind::Main,
                                        "",
                                        &aid_b,
                                        &sid,
                                        "",
                                        new_rev,
                                        &meta,
                                    )?;
                                }
                                Ok(())
                            })
                            .await;
                    }
                    let expected_rev = ledger.rev;
                    self.emit(PushEvent::ThreadLedgerUpdated(ledger));
                    // Decouple optional SmallModel ledger distillation off the critical path so
                    // Turn 2 & queued messages are never delayed by LLM HTTP latency.
                    if !self.uses_mock_only_agents()
                        && (!changed_files_summary.is_empty()
                            || terminal_output.chars().count() >= 280)
                    {
                        let store_bg = self.store.clone();
                        let sm_bg = Arc::clone(&self.small_model);
                        let events_bg = self.publisher.clone();
                        let tid_bg = run.thread_id.clone();
                        let rid_bg = run.id.clone();
                        let prompt_bg = run.prompt.clone();
                        let output_bg = terminal_output.clone();
                        let files_bg = changed_files_summary.clone();
                        tokio::spawn(async move {
                            if let Some(enriched) = enrich_thread_ledger_in_place(
                                &store_bg,
                                sm_bg.as_ref(),
                                &tid_bg,
                                expected_rev,
                                &rid_bg,
                                &prompt_bg,
                                &output_bg,
                                &files_bg,
                            )
                            .await
                            {
                                events_bg.emit(PushEvent::ThreadLedgerUpdated(enriched));
                            }
                        });
                    }
                }
                updated_run
            }
            Err(err) => {
                terminal_kind = Some(AttentionKind::RunFailed);
                terminal_error = Some(err.detail.clone());
                let code_str = serde_json::to_string(&err.code)
                    .unwrap_or_else(|_| "\"INTERNAL_ERROR\"".to_owned());
                let code_clean = code_str.trim_matches('"').to_owned();
                let rid = run.id.clone();
                let detail = err.detail.clone();
                self.store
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
                            Some(&code_clean),
                            Some(&detail),
                        )?;
                        Ok(cas.into_applied())
                    })
                    .await
            }
        };

        if let Ok(Some(updated)) = final_run {
            let rid_head = updated.id.clone();
            let head_cwd = orig_cwd.clone();
            let _ = tokio::task::spawn_blocking(move || {
                crate::execution::isolation::capture_private_turn_ref(
                    &head_cwd,
                    &format!("{rid_head}/head"),
                )
            })
            .await;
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
                    .and_then(|aid| exec_ctx.binding_map.get(aid).cloned().flatten());
                self.raise_terminal_activity_and_summarize(super::summary::TerminalActivityInput {
                    run: &updated,
                    kind,
                    primary_agent,
                    primary_binding,
                    cwd: &orig_cwd,
                    output_text: terminal_output,
                    changed_files: changed_files_summary,
                    error_detail: terminal_error,
                });
            }
        }
        let tid_clear = run.thread_id.clone();
        let rid_clear = run.id.clone();
        let released_owner = match self
            .store
            .run_write(move |s| s.clear_thread_active_run_if(&tid_clear, &rid_clear))
            .await
        {
            Ok(legato_db::CasOutcome::Applied(thread)) => {
                self.emit(PushEvent::ThreadUpdated(thread));
                true
            }
            _ => false,
        };
        self.unregister_worker(&run.id).await;
        if self.is_draining() {
            return;
        }

        // Drain queued work ONLY when this run released ownership (or thread is currently idle),
        // upholding Quint `QueueDrainsOnlyOnOwnerRelease`.
        if released_owner
            || self
                .store
                .get_thread(&run.thread_id)
                .ok()
                .is_some_and(|t| t.active_run_id.is_none())
        {
            self.drain_queued_asks_for_thread(&run.thread_id).await;
            self.drain_queued_notes_for_thread(&run.thread_id).await;
            self.drain_queued_thread_messages(&run.thread_id).await;
        }
    }

    async fn prepare_execution_workspace(
        &self,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
    ) -> (
        PathBuf,
        Option<WorktreeLease>,
        Option<SnapshotManifest>,
        Result<(), RpcError>,
    ) {
        let store = self.store.clone();
        let home = self.home_dir.clone();
        let root = ctx.cwd.clone();
        let run = run.clone();
        let nodes = nodes.to_vec();
        let seed = ctx.seed_diff_bytes.clone();
        let resuming = ctx.resuming;
        let prepared = tokio::task::spawn_blocking(move || {
            workspace::prepare(&store, &home, &root, &run, &nodes, resuming, seed.as_deref())
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))
        .and_then(|result| result);
        match prepared {
            Ok(ws) => (ws.cwd, ws.lease, ws.before, Ok(())),
            Err(error) => (ctx.cwd.clone(), None, None, Err(error)),
        }
    }

    pub(super) async fn execute_parallel_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        let isolate_each = run.isolation_mode == IsolationMode::WorktreeCow;
        let mut handles = Vec::with_capacity(nodes.len());
        for node in nodes {
            let engine = Arc::clone(self);
            let run_c = run.clone();
            let node_c = node.clone();
            let mut slot_ctx = ctx.clone();
            let shared_snap = pre_snapshot.cloned();
            handles.push(tokio::spawn(async move {
                // Keep result ordering and persisted output even when only one candidate needs work.
                if let Some(output) = resumed_output(&node_c, slot_ctx.resuming) {
                    let output = output?;
                    if isolate_each && node_c.status == NodeStatus::Succeeded {
                        let home = engine.home_dir.clone();
                        let store = engine.store.clone();
                        if let Some(patch) = tokio::task::spawn_blocking(move || {
                            workspace::recover_candidate_patch(&store, &home, &slot_ctx.cwd, &run_c, &node_c)
                        })
                        .await
                        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??
                        {
                            engine.emit(PushEvent::PatchUpdated(patch));
                        }
                    }
                    return Ok(output);
                }
                let mut slot_lease = None;
                let mut before_manifest = None;
                let lease_repo_root = slot_ctx.cwd.clone();
                if isolate_each {
                    let home = engine.home_dir.clone();
                    let root = slot_ctx.cwd.clone();
                    let store = engine.store.clone();
                    let run = run_c.clone();
                    let node = node_c.clone();
                    let resuming = slot_ctx.resuming;
                    let slot = tokio::task::spawn_blocking(move || {
                        workspace::candidate(&store, &home, &root, &run, &node, resuming)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    slot_ctx.cwd = PathBuf::from(&slot.record.worktree_path);
                    engine.emit(PushEvent::RunNodeUpdated(slot.node));
                    engine.emit(PushEvent::WorktreeLeaseUpdated(slot.record.clone()));
                    slot_lease = Some(slot.record);
                    before_manifest = Some(slot.before);
                }
                let exec_dir = slot_ctx.cwd.clone();
                let eff_snap = before_manifest.as_ref().or(shared_snap.as_ref());
                let output = engine
                    .execute_agent_node(&run_c, &node_c, &slot_ctx, eff_snap, &node_c.label)
                    .await?;

                if engine.is_interrupting() {
                    return Err(Self::draining_error());
                }

                // Persist per-candidate Patch if this candidate modified files in its isolated slot.
                if let (Some(lease), Some(before)) = (slot_lease, before_manifest) {
                    let store = engine.store.clone();
                    let record = lease.clone();
                    let node = node_c.clone();
                    let saved = tokio::task::spawn_blocking(move || {
                        workspace::save_candidate_patch(&store, &run_c, &node, &record, &before)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    let (saved_patch_id, saved_diff_text) = match saved {
                        Some((patch, text)) => {
                            let id = patch.id.clone();
                            engine.emit(PushEvent::PatchUpdated(patch));
                            (Some(id), text)
                        }
                        None => (None, String::new()),
                    };

                    // Verify with the epoch captured before execution, never a later owner's epoch.
                    let lid = &lease.id;
                    let captured_epoch = lease.lease_epoch;
                    engine
                        .finalize_candidate_verification(
                            lid,
                            captured_epoch,
                            saved_patch_id.as_deref(),
                            &exec_dir,
                            &lease_repo_root,
                            slot_ctx.auto_verify,
                            slot_ctx.verify_command.as_deref(),
                            &node_c.label,
                            &output,
                            &saved_diff_text,
                        )
                        .await;
                    if engine.is_interrupting() {
                        return Err(Self::draining_error());
                    }
                    let lid_u = lid.clone();
                    if let Ok(legato_db::CasOutcome::Applied(updated_lease)) = engine
                        .store
                        .run_write(move |s| {
                            s.transition_worktree_lease_cas(
                                &lid_u,
                                Some(captured_epoch),
                                &[WorktreeLeaseStatus::Running],
                                WorktreeLeaseStatus::AwaitingDecision,
                            )
                        })
                        .await
                    {
                        engine.emit(PushEvent::WorktreeLeaseUpdated(updated_lease));
                    }
                }

                Ok::<_, RpcError>(output)
            }));
        }

        let mut sections = Vec::new();
        // A failed candidate must not detach its siblings while they can still write.
        for result in futures_util::future::join_all(handles).await {
            let text = result
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
            sections.push(text);
        }
        Ok(sections.join("\n---\n\n"))
    }
}
