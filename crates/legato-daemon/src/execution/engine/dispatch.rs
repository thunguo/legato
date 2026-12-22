use std::path::{Path, PathBuf};
use std::sync::Arc;

use legato_protocol::{
    AttentionKind, ErrorCode, IsolationMode, MessageRole, PushEvent, RpcError, Run, RunNode,
    RunShape, RunStatus, WorktreeLeaseStatus,
};

use super::RunEngine;
use crate::execution::isolation::{
    SnapshotManifest, WorktreeLease, apply_raw_diff_elastic, capture_snapshot,
    diff_workspace_against_manifest, prepare_isolated_slot,
};
use crate::execution::ledger::{advance_thread_ledger, enrich_thread_ledger_in_place};

impl RunEngine {
    pub(super) async fn execute_run_task(
        self: Arc<Self>,
        run: Run,
        nodes: Vec<RunNode>,
        ctx: super::RunExecutionContext,
    ) {
        // Two-level concurrency semaphore (per-workspace + global limit) prevents laptop meltdown.
        let _concurrency_permits = self.resources.acquire_permits(&ctx.workspace_id).await;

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
            let rid_fail = run.id.clone();
            let detail = budget_err.detail.clone();
            if let Ok(legato_db::CasOutcome::Applied(failed)) = self
                .store
                .run_write(move |s| {
                    s.transition_run_status_cas(
                        &rid_fail,
                        &[RunStatus::Queued, RunStatus::Running],
                        RunStatus::Failed,
                        None,
                        Some("CONFLICT"),
                        Some(&detail),
                    )
                })
                .await
            {
                self.emit(PushEvent::RunUpdated(failed));
            }
            let tid_clear = run.thread_id.clone();
            let rid_clear = run.id.clone();
            if let Ok(legato_db::CasOutcome::Applied(thr)) = self
                .store
                .run_write(move |s| s.clear_thread_active_run_if(&tid_clear, &rid_clear))
                .await
            {
                self.emit(PushEvent::ThreadUpdated(thr));
            }
            self.active_cancels.lock().await.remove(&run.id);
            self.run_permissions.lock().await.remove(&run.id);
            return;
        }

        let rid_running = run.id.clone();
        match self
            .store
            .run_write(move |s| {
                s.transition_run_status_cas(
                    &rid_running,
                    &[RunStatus::Queued],
                    RunStatus::Running,
                    None,
                    None,
                    None,
                )
            })
            .await
        {
            Ok(legato_db::CasOutcome::Applied(running)) => {
                self.emit(PushEvent::RunUpdated(running));
            }
            Ok(legato_db::CasOutcome::Stale { .. }) => {
                // Run was already cancelled before starting; release ownership safely and exit.
                let tid_clear = run.thread_id.clone();
                let rid_clear = run.id.clone();
                if let Ok(legato_db::CasOutcome::Applied(thr)) = self
                    .store
                    .run_write(move |s| s.clear_thread_active_run_if(&tid_clear, &rid_clear))
                    .await
                {
                    self.emit(PushEvent::ThreadUpdated(thr));
                }
                self.active_cancels.lock().await.remove(&run.id);
                self.run_permissions.lock().await.remove(&run.id);
                return;
            }
            Err(_) => {}
        }

        let orig_cwd = ctx.cwd.clone();
        // Prepare isolation workspace (WorktreeCoW or DirectSnapshot) + pre-run atomic snapshot.
        let (exec_cwd, worktree_lease, pre_snapshot, seed_result) = self
            .prepare_execution_workspace(&run, &orig_cwd, ctx.seed_diff_bytes.as_deref())
            .await;
        let exec_ctx = super::RunExecutionContext {
            cwd: exec_cwd.clone(),
            ..ctx
        };

        let outcome: Result<String, RpcError> = if let Err(error) = seed_result {
            Err(error)
        } else {
            match run.shape {
                RunShape::Single => {
                    if let Some(node) = nodes.first() {
                        self.execute_agent_node(
                            &run,
                            node,
                            &exec_ctx,
                            pre_snapshot.as_ref(),
                            "Primary Answer",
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
                        let msg_opt = if status == RunStatus::Succeeded {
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
                        let updated = match cas {
                            legato_db::CasOutcome::Applied(u) => Some(u),
                            legato_db::CasOutcome::Stale { .. } => None,
                        };
                        Ok((msg_opt, updated))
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
                if status == RunStatus::Succeeded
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
        self.active_cancels.lock().await.remove(&run.id);
        self.active_steers.lock().await.remove(&run.id);
        self.run_permissions.lock().await.remove(&run.id);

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

    pub(super) async fn prepare_execution_workspace(
        &self,
        run: &Run,
        cwd: &Path,
        seed_diff_bytes: Option<&[u8]>,
    ) -> (
        PathBuf,
        Option<WorktreeLease>,
        Option<SnapshotManifest>,
        Result<(), RpcError>,
    ) {
        if !cwd.is_dir() || run.isolation_mode == IsolationMode::ReadOnly {
            return (cwd.to_path_buf(), None, None, Ok(()));
        }

        let store = self.store.clone();
        let home = self.home_dir.clone();
        let root = cwd.to_path_buf();
        let run_id = run.id.clone();
        let thread_id = run.thread_id.clone();
        let isolation = run.isolation_mode;
        let seed_owned = seed_diff_bytes.map(|b| b.to_vec());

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

            // Capture private Git Ref base snapshot (`refs/legato/turns/<run_id>/base`) for pure Turn Diffs.
            let _ = crate::execution::isolation::capture_private_turn_ref(
                &exec_dir,
                &format!("{run_id}/base"),
            );
            let manifest =
                match capture_snapshot(&store, &exec_dir, &thread_id, Some(&run_id), "pre_run") {
                    Ok((snap_id, manifest)) => {
                        let _ = store.update_run_base_snapshot(&run_id, &snap_id);
                        Some(manifest)
                    }
                    Err(_) => None,
                };
            // Carry forward interrupted `WorktreeCow` edits onto the fresh continuation worktree
            // AFTER `pre_run` snapshot so the resulting continuation patch captures the combined diff.
            let seed_result =
                seed_owned
                    .filter(|bytes| !bytes.is_empty())
                    .map_or(Ok(()), |bytes| {
                        crate::execution::isolation::patch_apply::enforce_diff_policy(
                            &store, &thread_id, &run_id, &exec_dir, &bytes,
                        )?;
                        apply_raw_diff_elastic("handoff_seed", &bytes, &exec_dir).map(|_| ())
                    });
            (exec_dir, lease, manifest, seed_result)
        })
        .await
        .unwrap_or_else(|err| {
            (
                cwd.to_path_buf(),
                None,
                None,
                Err(RpcError::new(ErrorCode::InternalError, err.to_string())),
            )
        })
    }

    async fn execute_parallel_nodes(
        self: &Arc<Self>,
        run: &Run,
        nodes: &[RunNode],
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
    ) -> Result<String, RpcError> {
        let isolate_each = run.shape == RunShape::Compare
            && run.isolation_mode == IsolationMode::WorktreeCow
            && ctx.cwd.is_dir();

        let mut handles = Vec::with_capacity(nodes.len());
        for node in nodes {
            let engine = Arc::clone(self);
            let run_c = run.clone();
            let node_c = node.clone();
            let mut slot_ctx = ctx.clone();
            let shared_snap = pre_snapshot.cloned();
            handles.push(tokio::spawn(async move {
                let mut exec_dir = slot_ctx.cwd.clone();
                let mut slot_lease = None;
                let mut before_manifest = None;

                let mut lease_id_opt: Option<String> = None;
                let mut lease_repo_root = slot_ctx.cwd.clone();
                if isolate_each {
                    let slot_id = format!("{}_{}", run_c.id, node_c.node_key);
                    let home = engine.home_dir.clone();
                    let root = slot_ctx.cwd.clone();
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
                        lease_repo_root = lease.repo_root.clone();
                        let nid_wt = node_c.id.clone();
                        let wt_path_str = exec_dir.display().to_string();
                        let tid_l = run_c.thread_id.clone();
                        let rid_l = run_c.id.clone();
                        let repo_str = lease.repo_root.display().to_string();
                        let base_ref_l = lease.base_ref.clone();
                        let base_snap_l = run_c.base_snapshot_id.clone();
                        if let Ok((updated_node, wt_rec)) = engine
                            .store
                            .run_write(move |s| {
                                let updated = s.update_run_node_worktree(&nid_wt, &wt_path_str)?;
                                let rec = s.create_worktree_lease(
                                    &tid_l,
                                    &rid_l,
                                    Some(&updated.id),
                                    &repo_str,
                                    &wt_path_str,
                                    base_ref_l.as_deref(),
                                    base_snap_l.as_deref(),
                                )?;
                                Ok((updated, rec))
                            })
                            .await
                        {
                            lease_id_opt = Some(wt_rec.id.clone());
                            engine.emit(PushEvent::RunNodeUpdated(updated_node));
                            engine.emit(PushEvent::WorktreeLeaseUpdated(wt_rec));
                        }
                        slot_lease = Some(lease);
                        before_manifest = Some(manifest);
                    }
                }

                slot_ctx.cwd = exec_dir.clone();
                let eff_snap = before_manifest.as_ref().or(shared_snap.as_ref());
                let output = engine
                    .execute_agent_node(&run_c, &node_c, &slot_ctx, eff_snap, &node_c.label)
                    .await?;

                // Persist per-candidate Patch if this candidate modified files in its isolated slot.
                let mut saved_patch_id: Option<String> = None;
                let mut saved_diff_text = String::new();
                if let Some(before) = before_manifest {
                    let store_diff = engine.store.clone();
                    let dir_diff = exec_dir.clone();
                    let computed_opt = tokio::task::spawn_blocking(move || {
                        diff_workspace_against_manifest(&store_diff, &dir_diff, &before).ok()
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(computed) = computed_opt
                        && !computed.files_changed.is_empty()
                    {
                        saved_diff_text = computed.diff_text.clone();
                        let wt_str = slot_lease
                            .as_ref()
                            .map(|l| l.worktree_path.display().to_string());
                        let base_ref = slot_lease.as_ref().and_then(|l| l.base_ref.clone());
                        let summary = format!(
                            "{} · {} file(s) changed",
                            node_c.label,
                            computed.files_changed.len()
                        );
                        let rid = run_c.id.clone();
                        let nid = node_c.id.clone();
                        let tid = run_c.thread_id.clone();
                        let label = node_c.label.clone();
                        let diff_text = computed.diff_text;
                        let files_changed = computed.files_changed;
                        if let Ok(patch) = engine
                            .store
                            .run_write(move |s| {
                                s.create_patch(
                                    &rid,
                                    Some(&nid),
                                    &tid,
                                    &label,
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
                            saved_patch_id = Some(patch.id.clone());
                            engine.emit(PushEvent::PatchUpdated(patch));
                        }
                    }
                }

                // D8 Auto-verify candidate slot (<= 30s) + generate 1-line strategy summary,
                // then mark lease as awaiting_decision (keeps worktree alive for G2 / D12).
                if let Some(ref lid) = lease_id_opt {
                    let lid_chk = lid.clone();
                    let captured_epoch = engine
                        .store
                        .run_read(move |s| s.get_worktree_lease(&lid_chk).map(|l| l.lease_epoch))
                        .await
                        .unwrap_or(1);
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
        for handle in handles {
            let text = handle
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
            sections.push(text);
        }
        Ok(sections.join("\n---\n\n"))
    }
}
