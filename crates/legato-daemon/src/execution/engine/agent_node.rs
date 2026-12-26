use std::path::Path;
use std::sync::Arc;

use legato_db::NewAttentionItem;
use legato_protocol::{
    AgentBinding, AttentionKind, AttentionOption, AttentionSummaryState, BindingScopeKind,
    ErrorCode, FailoverOfferEvent, FailoverPolicyMode, HandoffMode, IsolationMode,
    NativePermissionSelection, NodeStatus, PermissionContextKind, PermissionMode,
    PermissionRiskTier, PushEvent, RpcError, Run, RunDeltaEvent, RunNode, RunShape,
};
use tokio::sync::mpsc;

use super::RunEngine;
use crate::execution::context_spine::{
    ContextSpineInput, NativeSessionSource, prepare_agent_attempt_context,
};
use crate::execution::isolation::{SnapshotManifest, diff_workspace_against_manifest};
use crate::execution::routing::{current_slot_for_run, format_slot_label, next_failover_candidate};
use crate::execution::types::{AdapterRunRequest, BridgeAttentionContext};
use crate::infra::orchestration_store::{
    classify_cli_failure, execution_slot_key, is_failover_eligible,
};
use crate::infra::runtime_contracts::RunMcpRegistration;

impl RunEngine {
    pub(super) async fn execute_agent_node(
        &self,
        run: &Run,
        node: &RunNode,
        ctx: &super::RunExecutionContext,
        pre_snapshot: Option<&SnapshotManifest>,
        role_label: &str,
    ) -> Result<String, RpcError> {
        let cwd = ctx.cwd.as_path();
        let workspace_id = ctx.workspace_id.as_str();
        let references = ctx.references.as_slice();
        let excluded_memory_ids = ctx.excluded_memory_ids.as_slice();
        let reasoning_map = &ctx.reasoning_map;
        let binding_map = &ctx.binding_map;
        let cancel_rx = ctx.cancel_rx.clone();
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
        let mut failover_perm_override: Option<(NativePermissionSelection, PermissionRiskTier)> =
            None;
        let mut carry_over_mcp_grants = None;

        let nid_running = node.id.clone();
        let mut attempt_epoch = node.attempt_epoch;
        let running = self
            .store
            .run_write(move |s| {
                s.update_run_node_if_epoch(
                    &nid_running,
                    attempt_epoch,
                    NodeStatus::Running,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
            })
            .await?
            .into_applied()
            .ok_or_else(|| RpcError::new(ErrorCode::Conflict, "stale agent attempt"))?;
        attempt_epoch = running.attempt_epoch;
        self.emit(PushEvent::RunNodeUpdated(running));

        for attempt_idx in 0..MAX_FAILOVER_ATTEMPTS {
            if self.is_interrupting() {
                return Err(Self::draining_error());
            }
            if attempt_idx > 0 {
                let _admission = self.admission().await?;
                // Fence out any late callback from the previous attempt before launching failover.
                let nid_adv = node.id.clone();
                attempt_epoch = self
                    .store
                    .run_write(move |s| s.advance_node_attempt_epoch(&nid_adv))
                    .await?
                    .attempt_epoch;
            }
            let slot_key = execution_slot_key(&current_slot);
            tried_keys.push(slot_key.clone());
            let agent_id = current_slot.agent_id.clone();

            // G6: Scope native CLI session bindings so Discuss / Compare / Workflow branches
            // NEVER clobber the thread's `main` native CLI session binding.
            let (binding_scope_kind, binding_scope_id) = match run.shape {
                RunShape::Single => (BindingScopeKind::Main, String::new()),
                RunShape::Discuss => (BindingScopeKind::Discuss, run.id.clone()),
                RunShape::Compare => (BindingScopeKind::Compare, node.id.clone()),
                RunShape::Dag => (BindingScopeKind::Workflow, node.id.clone()),
            };

            // Live Context Spine: decide HotResume vs CrossAgentPacket vs Fresh and push receipt.
            let effective_prompt = node.input_text.as_deref().unwrap_or(&run.prompt).to_owned();
            let store_ctx = self.store.clone();
            let rid_ctx = run.id.clone();
            let tid_ctx = run.thread_id.clone();
            let wid_ctx = workspace_id.to_owned();
            let aid_ctx = agent_id.clone();
            let slot_ctx = slot_key.clone();
            let scope_id_ctx = binding_scope_id.clone();
            let cwd_ctx = cwd.to_path_buf();
            let refs_ctx = references.to_vec();
            let excl_ctx = excluded_memory_ids.to_vec();
            let node_id_ctx = node.id.clone();
            let resuming = ctx.resuming;
            let mut prepared = tokio::task::spawn_blocking(move || {
                let source = if attempt_idx > 0 {
                    NativeSessionSource::Fresh
                } else if resuming {
                    NativeSessionSource::InterruptedNode(&node_id_ctx)
                } else {
                    NativeSessionSource::Scoped
                };
                let prepared = prepare_agent_attempt_context(
                    &store_ctx,
                    ContextSpineInput {
                        run_id: &rid_ctx,
                        thread_id: &tid_ctx,
                        workspace_id: &wid_ctx,
                        target_agent_id: &aid_ctx,
                        target_slot_key: Some(&slot_ctx),
                        binding_scope_kind,
                        binding_scope_id: &scope_id_ctx,
                        cwd: &cwd_ctx,
                        prompt: &effective_prompt,
                        references: &refs_ctx,
                        excluded_memory_ids: &excl_ctx,
                    },
                    source,
                )?;
                // Record a reused session before launch. Fresh attempts (including
                // failover) clear stale IDs until the bridge acquires a new one.
                store_ctx.set_run_node_native_session(
                    &node_id_ctx,
                    attempt_epoch,
                    &slot_ctx,
                    &cwd_ctx.display().to_string(),
                    prepared.resume_session_id.as_deref(),
                )?;
                Ok::<_, RpcError>(prepared)
            })
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
            if ctx.resuming {
                let id = run.id.clone();
                let effects = self.store.run_read(move |s| s.completed_side_effect_summary(&id)).await?;
                if !effects.is_empty() {
                    let context = prepared.system_context.get_or_insert_with(String::new);
                    context.push_str("\nPreviously issued external operations (do not repeat completed operations):\n");
                    context.push_str(&effects);
                }
            }
            let prepared_memory_rev = prepared.injected_memory_rev;
            let prepared_ledger_rev = prepared.injected_ledger_rev;
            let prepared_included_count = prepared.included_count;
            let prepared_total_count = prepared.total_count;
            let prepared_truncated_count = prepared.truncated_count;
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
            }
            let prepared_mode_str = match prepared.receipt.mode {
                HandoffMode::HotResume => "hot_resume",
                HandoffMode::CrossAgentPacket => "cross_agent_packet",
                HandoffMode::Fresh => "fresh",
            }
            .to_owned();
            if let Ok(payload) = serde_json::to_string(&prepared.receipt) {
                let rid_ev = run.id.clone();
                let nid_ev = node.id.clone();
                let tid_ev = run.thread_id.clone();
                let _ = self
                    .store
                    .run_write(move |s| {
                        s.append_event(
                            &rid_ev,
                            Some(&nid_ev),
                            &tid_ev,
                            "handoff_prepared",
                            &payload,
                        )
                    })
                    .await;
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
                    let legacy_perm_mode = self
                        .permission_mode_for_run(&run.id, run.isolation_mode)
                        .await;
                    let perm_ctx_kind = if run.isolation_mode == IsolationMode::WorktreeCow {
                        PermissionContextKind::Worktree
                    } else {
                        PermissionContextKind::Workspace
                    };
                    let agent_schema = self
                        .agents
                        .info_for(&agent_id)
                        .map(|a| a.permission_schema)
                        .unwrap_or_else(|| {
                            crate::infra::harness_permissions::permission_schema_for_harness(
                                &agent_id, None, None,
                            )
                        });
                    let ws_id_perm = ws_id.clone();
                    let aid_perm = agent_id.clone();
                    let saved_ws_perm = self
                        .store
                        .run_read(move |s| {
                            s.get_workspace_harness_permission(
                                &ws_id_perm,
                                perm_ctx_kind,
                                &aid_perm,
                            )
                        })
                        .await
                        .ok()
                        .flatten();

                    // Transparent native permission resolution (zero silent `Ask -> Auto` rewrite in WorktreeCow!):
                    // UI displays & persists Workspace vs Worktree defaults separately via `workspace_harness_permissions`.
                    let requested = ctx
                        .native_permission_map
                        .get(&agent_id)
                        .and_then(Option::as_ref)
                        .or(ctx.default_native_permission.as_ref());
                    let (effective_native_perm, active_risk_tier, effective_smart_assist) =
                        if run.isolation_mode == IsolationMode::ReadOnly {
                            let selection = requested
                                .filter(|sel| {
                                    agent_id == "codex"
                                        && run.shape == RunShape::Single
                                        && crate::infra::harness_permissions::codex_sandboxed_read(sel)
                                })
                                .cloned()
                                .unwrap_or_else(|| {
                                    crate::infra::harness_permissions::selection_from_legacy_permission(
                                        &agent_id,
                                        PermissionMode::ReadOnly,
                                    )
                                });
                            (selection, PermissionRiskTier::ReadOnly, false)
                        } else if let Some((fo_sel, fo_tier)) = failover_perm_override.take() {
                            let assist = ctx
                                .smart_risk_assist_map
                                .get(&agent_id)
                                .copied()
                                .flatten()
                                .or(ctx.default_smart_risk_assist)
                                .or(current_slot.smart_risk_assist)
                                .or_else(|| saved_ws_perm.as_ref().map(|p| p.smart_risk_assist))
                                .unwrap_or(legacy_perm_mode != PermissionMode::Ask);
                            (fo_sel, fo_tier, assist)
                        } else {
                            let explicit_sel = requested
                                .cloned()
                                .or_else(|| current_slot.native_permission.clone());
                            let sel = if let Some(s) = explicit_sel {
                                s
                            } else if let Some(ref saved) = saved_ws_perm {
                                saved.selection.clone()
                            } else if ctx.explicit_legacy_permission {
                                crate::infra::harness_permissions::selection_from_legacy_permission(
                                    &agent_id,
                                    legacy_perm_mode,
                                )
                            } else if perm_ctx_kind == PermissionContextKind::Worktree {
                                agent_schema.recommended_worktree_default.clone()
                            } else {
                                agent_schema.recommended_workspace_default.clone()
                            };
                            let tier = crate::infra::harness_permissions::risk_tier_of_selection(
                                &agent_id,
                                &agent_schema,
                                &sel,
                            );
                            let assist = ctx
                                .smart_risk_assist_map
                                .get(&agent_id)
                                .copied()
                                .flatten()
                                .or(ctx.default_smart_risk_assist)
                                .or(current_slot.smart_risk_assist)
                                .or_else(|| saved_ws_perm.as_ref().map(|p| p.smart_risk_assist))
                                .unwrap_or(legacy_perm_mode != PermissionMode::Ask);
                            (sel, tier, assist)
                        };
                    let perm_mode = if run.isolation_mode == IsolationMode::ReadOnly {
                        PermissionMode::ReadOnly
                    } else if ctx.explicit_legacy_permission
                        && ctx.default_native_permission.is_none()
                        && ctx
                            .native_permission_map
                            .get(&agent_id)
                            .and_then(Option::as_ref)
                            .is_none()
                        && saved_ws_perm.is_none()
                    {
                        legacy_perm_mode
                    } else {
                        active_risk_tier.to_compat_permission_mode(effective_smart_assist)
                    };
                    let slot_label = current_slot.label.clone().unwrap_or_else(|| {
                        format_slot_label(&self.agents, &agent_id, &current_slot.binding)
                    });
                    let (gw_target_id, gw_model) = match &current_slot.binding {
                        AgentBinding::LegatoGateway {
                            target_id,
                            default_model,
                        } => (
                            Some(target_id.clone()),
                            current_slot.model.clone().or_else(|| default_model.clone()),
                        ),
                        AgentBinding::NativeOfficial => (None, current_slot.model.clone()),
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
                    self.mcp_hub
                        .set_run_governance(
                            &run_mcp_token,
                            perm_mode,
                            active_risk_tier,
                            legato_protocol::ActionSurface::AgentMcp,
                            0,
                            attempt_epoch,
                        )
                        .await;

                    // Append progressive Skill disclosure summary (names + 1-line descriptions ONLY)
                    // plus any explicitly activated `$skill` / `@mcp:` directives onto system context.
                    let effective_system_context =
                        crate::execution::context_spine::with_run_capabilities(
                            prepared.system_context,
                            &mcp_inj,
                        );

                    // Persist full auditable Context Receipt for this run/node so users can inspect
                    // exact injected markdown, counts, activated `$skill`, and `@mcp:` servers.
                    {
                        let injected_md = effective_system_context.clone().unwrap_or_default();
                        let prompt_tokens_est = injected_md.chars().count() / 4;
                        let receipt_row = legato_db::NewContextReceipt {
                            run_id: run.id.clone(),
                            node_id: Some(node.id.clone()),
                            thread_id: run.thread_id.clone(),
                            agent_id: agent_id.clone(),
                            mode: prepared_mode_str.clone(),
                            included_count: prepared_included_count
                                + mcp_inj.activated_skills.len()
                                + mcp_inj.prioritized_mcps.len(),
                            total_count: prepared_total_count
                                + mcp_inj.activated_skills.len()
                                + mcp_inj.prioritized_mcps.len(),
                            truncated_count: prepared_truncated_count,
                            prompt_tokens_est,
                            injected_markdown: injected_md,
                            activated_skills: mcp_inj.activated_skills.clone(),
                            prioritized_mcps: mcp_inj.prioritized_mcps.clone(),
                        };
                        let _ = self
                            .store
                            .run_write(move |s| s.save_context_receipt(receipt_row))
                            .await;
                    }

                    let (steer_tx, steer_rx) = mpsc::unbounded_channel::<String>();
                    let compacting_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    if run.shape == RunShape::Single {
                        self.active_steers.lock().await.insert(
                            run.id.clone(),
                            super::LiveSteerHandle {
                                agent_id: agent_id.clone(),
                                tx: steer_tx,
                                compacting: Arc::clone(&compacting_flag),
                            },
                        );
                    }
                    let custom_acp_spec = self.agents.custom_acp_spec_for(&agent_id);

                    let disable_claude_auto_memory = agent_id == "claude"
                        && self
                            .store
                            .run_read(legato_db::Store::get_memory_auto_settings)
                            .await
                            .ok()
                            .is_some_and(|s| {
                                s.claude_native_mode
                                    == legato_protocol::ClaudeNativeMemoryMode::StrictDisable
                            });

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
                            native_session_epoch: Some(attempt_epoch),
                            run_epoch: Some(run.run_epoch),
                            attempt_count: Some(node.attempt_count),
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
                            native_permission: Some(effective_native_perm.clone()),
                            permission_risk_tier: active_risk_tier,
                            smart_risk_assist: effective_smart_assist,
                            cancel_rx: cancel_rx.clone(),
                            steer_rx: Some(Arc::new(tokio::sync::Mutex::new(steer_rx))),
                            compacting: Some(compacting_flag),
                            custom_acp_spec,
                        }),
                        mcp_injection: Some(mcp_inj),
                        native_permission: Some(effective_native_perm.clone()),
                        disable_claude_auto_memory,
                    };

                    let run_res = adapter.run_streaming(req, chunk_tx).await;
                    if let Ok(ref out) = run_res
                        && let Some((ref modes, ref cur)) = out.discovered_acp_modes
                    {
                        self.agents.record_discovered_acp_modes(
                            &agent_id,
                            modes.clone(),
                            cur.clone(),
                        );
                    }
                    if run.shape == RunShape::Single {
                        self.active_steers.lock().await.remove(&run.id);
                    }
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

                    (run_res, active_risk_tier)
                }
                Err(err) => (Err(err), PermissionRiskTier::Interactive),
            };
            let (result, attempt_risk_tier) = result;

            if self.is_interrupting() {
                return Err(Self::draining_error());
            }
            if *cancel_rx.borrow() {
                let nid_c = node.id.clone();
                if let Ok(legato_db::CasOutcome::Applied(cancelled)) = self
                    .store
                    .run_write(move |s| {
                        s.update_run_node_if_epoch(
                            &nid_c,
                            attempt_epoch,
                            NodeStatus::Cancelled,
                            None,
                            None,
                            None,
                            None,
                            None,
                        )
                    })
                    .await
                {
                    self.emit(PushEvent::RunNodeUpdated(cancelled));
                }
                return Ok(String::new());
            }

            match result {
                Ok(out) => {
                    if let Some(orch) = self.agents.orchestration() {
                        orch.slot_cooldowns.record_success(&slot_key);
                    }
                    // Persist native CLI session binding tagged with exact slot_key and last_injected_memory_rev
                    // so HotResume detects memory changes accurately and cross-source switches never reuse incompatible sessions.
                    let reported_sid = out.native_session_id.filter(|sid| !sid.trim().is_empty());
                    let tid_s = run.thread_id.clone();
                    let aid_s = agent_id.clone();
                    let cwd_str = cwd.display().to_string();
                    let nid_s = node.id.clone();
                    let full_text_db = out.full_text.clone();
                    let tokens_in = out.tokens_in;
                    let tokens_out = out.tokens_out;
                    let meta_json = serde_json::json!({
                        "slot_key": slot_key,
                        "last_injected_memory_rev": prepared_memory_rev,
                        "cwd": cwd_str,
                    })
                    .to_string();
                    if let legato_db::CasOutcome::Applied(done_node) = self
                        .store
                        .run_write(move |s| {
                            // Custom adapters may report the ID only at completion. If
                            // omitted, keep the last confirmed ID, including any fallback.
                            let acquired_sid = s.run_node_native_session(&nid_s)?;
                            if let Some(sid) = reported_sid.as_deref()
                                && acquired_sid.as_deref() != Some(sid)
                            {
                                s.set_run_node_native_session(
                                    &nid_s,
                                    attempt_epoch,
                                    &slot_key,
                                    &cwd_str,
                                    Some(sid),
                                )?;
                            }
                            let cas = s.update_run_node_if_epoch(
                                &nid_s,
                                attempt_epoch,
                                NodeStatus::Succeeded,
                                Some(&full_text_db),
                                Some(0),
                                Some(tokens_in),
                                Some(tokens_out),
                                None,
                            )?;
                            if cas.is_applied()
                                && let Some(native_sid) = reported_sid.or(acquired_sid).as_deref()
                            {
                                let _ = s.upsert_scoped_native_binding(
                                    &tid_s,
                                    binding_scope_kind,
                                    &binding_scope_id,
                                    &aid_s,
                                    native_sid,
                                    &cwd_str,
                                    prepared_ledger_rev,
                                    &meta_json,
                                );
                            }
                            Ok(cas)
                        })
                        .await?
                    {
                        self.emit(PushEvent::RunNodeUpdated(done_node));
                    }
                    return Ok(out.full_text);
                }
                Err(err) => {
                    let failure_kind = classify_cli_failure(&err.detail);
                    if is_failover_eligible(failure_kind)
                        && let Some(orch) = self.agents.orchestration()
                    {
                        orch.slot_cooldowns
                            .record_failure(&slot_key, failure_kind, &err.detail);
                        use legato_protocol::ExecutionFailureKind::{QuotaExhausted, RateLimited};
                        if matches!(failure_kind, QuotaExhausted | RateLimited)
                            && let Some(reset_at_ms) = orch.slot_cooldowns.cooldown_reset_at_ms(&slot_key)
                        {
                            let provider_id = match &current_slot.binding {
                                AgentBinding::NativeOfficial => None,
                                AgentBinding::LegatoGateway { target_id, .. } => Some(target_id.clone()),
                            };
                            self.resources.register_rate_limit_hold(
                                legato_protocol::RateLimitHold {
                                    slot_key: slot_key.clone(),
                                    provider_id,
                                    account_scoped: failure_kind == QuotaExhausted,
                                    reason: if failure_kind == QuotaExhausted {
                                        "Account quota exhausted".to_owned()
                                    } else {
                                        "Slot rate limited".to_owned()
                                    },
                                    reset_at_ms,
                                    held_run_ids: Vec::new(),
                                },
                                &self.publisher,
                            ).await;
                        } else {
                            self.resources.notify_change();
                        }

                        if let Some(next_slot) = next_failover_candidate(&self.agents, &tried_keys)
                        {
                            let changed_files_count =
                                if run.isolation_mode == IsolationMode::ReadOnly {
                                    0
                                } else if let Some(before) = pre_snapshot {
                                    diff_workspace_against_manifest(&self.store, cwd, before)
                                        .map(|d| d.files_changed.len())
                                        .unwrap_or(0)
                                } else {
                                    0
                                };

                            let policy = orch.get_auto_routing().failover_policy;
                            let mut auto_proceed = match policy {
                                FailoverPolicyMode::AlwaysAuto => true,
                                FailoverPolicyMode::SmartTiered => changed_files_count == 0,
                                FailoverPolicyMode::ManualOnly => false,
                            };

                            // Phase 1 Failover Non-Escalation Guard (§2.3):
                            // Never silently escalate `PermissionRiskTier` when handing off to `next_slot`.
                            // Prefer automatic safe downgrade to the highest native option <= `attempt_risk_tier`;
                            // if no non-escalating native mode exists, force `FailoverOffer` confirmation!
                            let next_schema = self
                                .agents
                                .info_for(&next_slot.agent_id)
                                .map(|a| a.permission_schema)
                                .unwrap_or_else(|| {
                                    crate::infra::harness_permissions::permission_schema_for_harness(
                                        &next_slot.agent_id,
                                        None,
                                        None,
                                    )
                                });
                            let perm_ctx_kind = if run.isolation_mode == IsolationMode::WorktreeCow
                            {
                                PermissionContextKind::Worktree
                            } else {
                                PermissionContextKind::Workspace
                            };
                            let ws_id_fo = workspace_id.to_owned();
                            let next_aid_fo = next_slot.agent_id.clone();
                            let next_saved_perm = self
                                .store
                                .run_read(move |s| {
                                    s.get_workspace_harness_permission(
                                        &ws_id_fo,
                                        perm_ctx_kind,
                                        &next_aid_fo,
                                    )
                                })
                                .await
                                .ok()
                                .flatten();
                            let desired_next_sel = next_slot
                                .native_permission
                                .clone()
                                .or_else(|| next_saved_perm.map(|p| p.selection))
                                .unwrap_or_else(|| {
                                    if perm_ctx_kind == PermissionContextKind::Worktree {
                                        next_schema.recommended_worktree_default.clone()
                                    } else {
                                        next_schema.recommended_workspace_default.clone()
                                    }
                                });
                            let downgrade_check =
                                crate::infra::harness_permissions::downgrade_selection_for_tier(
                                    &next_slot.agent_id,
                                    &next_schema,
                                    &desired_next_sel,
                                    attempt_risk_tier,
                                );
                            let mut permission_boundary_note = String::new();
                            let mut escalation_blocked = false;
                            match downgrade_check {
                                Some((safe_sel, safe_tier, was_downgraded)) => {
                                    if was_downgraded {
                                        let desc = crate::infra::harness_permissions::describe_selection_short(&safe_sel);
                                        permission_boundary_note = format!(
                                            " · 权限已安全降档为 `{desc}`（不高于原权限等级）"
                                        );
                                    }
                                    failover_perm_override = Some((safe_sel, safe_tier));
                                }
                                None => {
                                    auto_proceed = false;
                                    escalation_blocked = true;
                                }
                            }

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
                                    "自动接力：{from_label} 触发限额/异常 → {to_label}{permission_boundary_note}"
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
                                    slot_key: Some(execution_slot_key(&next_slot)),
                                    slot_label: Some(to_label.clone()),
                                    group_key: Some(run.id.clone()),
                                    title: format!("{from_label} 受限，已交给 {to_label} 继续"),
                                    question: summary.clone(),
                                    consequence: String::new(),
                                    evidence_json: serde_json::json!({
                                        "from_slot": from_label,
                                        "to_slot": to_label,
                                        "failure_kind": failure_kind,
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
                                attempt_epoch,
                                from_slot: current_slot.clone(),
                                suggested_slot: next_slot.clone(),
                                failure_kind,
                                reason: err.detail.clone(),
                                changed_files_count,
                                prompt: node
                                    .input_text
                                    .clone()
                                    .unwrap_or_else(|| run.prompt.clone()),
                                created_at: chrono::Utc::now().timestamp_millis(),
                            };
                            let offer_json =
                                serde_json::to_string(&offer).unwrap_or_else(|_| "{}".to_owned());
                            let rid_fo = run.id.clone();
                            let nid_fo = node.id.clone();
                            let tid_fo = run.thread_id.clone();
                            let offer_json_ev = offer_json.clone();
                            let _ = self
                                .store
                                .run_write(move |s| {
                                    s.append_event(
                                        &rid_fo,
                                        Some(&nid_fo),
                                        &tid_fo,
                                        "failover_offered",
                                        &offer_json_ev,
                                    )
                                })
                                .await;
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
                                slot_key: Some(execution_slot_key(&current_slot)),
                                slot_label: Some(from_label.clone()),
                                group_key: Some(run.id.clone()),
                                title: format!("{from_label} 受限，是否由 {to_label} 接力继续？"),
                                question: if escalation_blocked {
                                    format!(
                                        "目标槽位 {to_label} 没有不高于原权限等级的原生档位，已暂停自动接力以防静默提权。确认后将以 {to_label} 的配置继续执行（当前改动文件数：{changed_files_count}）。"
                                    )
                                } else {
                                    format!(
                                        "当前工作区已有 {changed_files_count} 个文件改动。确认后将携带 Context Spine 与当前 Diff 交给 {to_label} 继续完成。"
                                    )
                                },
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

                    let nid_f = node.id.clone();
                    if let Ok(legato_db::CasOutcome::Applied(failed_node)) = self
                        .store
                        .run_write(move |s| {
                            s.update_run_node_if_epoch(
                                &nid_f,
                                attempt_epoch,
                                NodeStatus::Failed,
                                None,
                                Some(1),
                                None,
                                None,
                                Some("AGENT_EXECUTION_FAILED"),
                            )
                        })
                        .await
                    {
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
}

#[derive(Debug, Clone)]
pub(super) struct CommandNodeOutcome {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub combined: String,
    pub success: bool,
}

impl RunEngine {
    pub(super) async fn execute_command_node_detailed(
        &self,
        run: &Run,
        node: &RunNode,
        ctx: &super::RunExecutionContext,
        repo_root: &Path,
    ) -> Result<CommandNodeOutcome, RpcError> {
        let cmd_str = node.input_text.as_deref().unwrap_or("").trim();
        if cmd_str.is_empty() {
            return Err(RpcError::new(
                ErrorCode::WorkflowInvalid,
                "command node missing command",
            ));
        }

        let cwd = &ctx.cwd;
        let evaluator = crate::infra::PolicyEvaluator::new(self.store.clone());
        let scope = crate::infra::PolicyEvalContext {
            workspace_id: Some(&ctx.workspace_id),
            workspace_root: Some(repo_root),
            thread_id: Some(&run.thread_id),
            run_id: Some(&run.id),
            ..Default::default()
        };
        let mut p_dec =
            evaluator.evaluate_command_for_harness(cmd_str, Some(cwd), &scope, "workflow");
        // Unmatched Ask defers to the workflow. Explicit Ask and risk hardlines
        // require confirmation even if a rule changed after launch validation.
        if p_dec.effect == legato_protocol::PolicyEffect::Ask && p_dec.origin.is_some() {
            let (_, _, thread_title) = self.thread_context_meta(&run.thread_id);
            let bridge = BridgeAttentionContext {
                native_session_epoch: None,
                run_epoch: Some(run.run_epoch),
                attempt_count: Some(node.attempt_count),
                attention: self.attention.clone(),
                workspace_id: ctx.workspace_id.clone(),
                workspace_name: ctx.workspace_label.clone(),
                thread_id: run.thread_id.clone(),
                thread_title,
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                agent_id: "workflow".to_owned(),
                slot_key: None,
                slot_label: None,
                original_input: run.prompt.clone(),
                permission_mode: PermissionMode::Ask,
                native_permission: None,
                permission_risk_tier: PermissionMode::Ask.to_risk_tier(),
                smart_risk_assist: false,
                cancel_rx: ctx.cancel_rx.clone(),
                steer_rx: None,
                compacting: None,
                custom_acp_spec: None,
            };
            let options = [("allow", "允许本次"), ("deny", "拒绝")]
                .into_iter()
                .map(|(action, label)| AttentionOption {
                    id: action.to_owned(),
                    label: label.to_owned(),
                    action: Some(action.to_owned()),
                    description: None,
                    high_impact: action == "allow",
                })
                .collect();
            let evidence = serde_json::json!({
                "harness": "workflow", "method": "command", "command": cmd_str, "cwd": cwd
            });
            let (decision, ack) = crate::execution::protocol::request_attention_decision(
                &bridge,
                AttentionKind::Permission,
                node.label.clone(),
                cmd_str.to_owned(),
                p_dec.reason.clone(),
                evidence.to_string(),
                options,
                false,
                Some(node.id.clone()),
            )
            .await?;
            let _ = ack.send(Ok(legato_protocol::NoteDeliveryMode::None));
            if decision.action != legato_protocol::AttentionDecisionAction::Allow
                || decision
                    .command_override
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
            {
                p_dec.effect = legato_protocol::PolicyEffect::Deny;
                p_dec.reason = decision
                    .note
                    .unwrap_or_else(|| "Workflow command was not approved".to_owned());
            } else {
                p_dec =
                    evaluator.evaluate_command_for_harness(cmd_str, Some(cwd), &scope, "workflow");
            }
        }
        let command_epoch = node.attempt_epoch;
        if p_dec.effect == legato_protocol::PolicyEffect::Deny {
            let nid_deny = node.id.clone();
            let reason_db = p_dec.reason.clone();
            if let Ok(legato_db::CasOutcome::Applied(failed_node)) = self
                .store
                .run_write(move |s| {
                    s.update_run_node_if_epoch(
                        &nid_deny,
                        command_epoch,
                        NodeStatus::Failed,
                        Some(&reason_db),
                        Some(126),
                        None,
                        None,
                        Some("PERMISSION_DENIED"),
                    )
                })
                .await
            {
                self.emit(PushEvent::RunNodeUpdated(failed_node));
            }
            return Err(RpcError::new(ErrorCode::Unauthorized, p_dec.reason));
        }

        let nid_cmd_run = node.id.clone();
        let running = self
            .store
            .run_write(move |s| {
                s.update_run_node_if_epoch(
                    &nid_cmd_run,
                    command_epoch,
                    NodeStatus::Running,
                    None,
                    None,
                    None,
                    None,
                    None,
                )
            })
            .await?
            .into_applied()
            .ok_or_else(|| RpcError::new(ErrorCode::Conflict, "stale workflow command attempt"))?;
        self.emit(PushEvent::RunNodeUpdated(running));

        let mut cmd_owned = cmd_str.to_owned();
        let effect_store = self.store.clone();
        let effect_run = run.id.clone();
        let effect_node = node.id.clone();
        let effect_epoch = node.attempt_epoch;
        let run_dir = cwd.clone();
        let env_pairs =
            crate::execution::isolation::shared_worktree_env_for_slot(repo_root, &node.id);
        let (effects, cmd_owned) = tokio::task::spawn_blocking(move || {
            let effects = crate::execution::external_effects::CommandEffects::reserve(
                &effect_store,
                legato_db::EffectScope::Node {
                    run_id: &effect_run,
                    node_id: &effect_node,
                    attempt_epoch: effect_epoch,
                },
                &mut cmd_owned,
            )?;
            Ok::<_, RpcError>((effects, cmd_owned))
        })
        .await
        .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        let mut cmd = tokio::process::Command::new("sh");
        cmd.arg("-c")
            .arg(cmd_owned)
            .current_dir(run_dir)
            .envs(env_pairs);
        let output = super::drain::run_command(cmd, ctx.cancel_rx.clone()).await;
        let success = output.as_ref().ok().map(|o| o.status.success());
        let effect_store = self.store.clone();
        tokio::task::spawn_blocking(move || effects.finish(&effect_store, success))
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        let output = output?;

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let combined = if stderr.is_empty() {
            stdout.clone()
        } else {
            format!("{stdout}\n{stderr}")
        };
        let exit_code = output.status.code().unwrap_or(-1);
        let success = output.status.success();

        let nid_done = node.id.clone();
        let combined_db = combined.clone();
        let status = if success {
            NodeStatus::Succeeded
        } else {
            NodeStatus::Failed
        };
        let err_code = (!success).then_some("AGENT_EXECUTION_FAILED");
        let done_node = self
            .store
            .run_write(move |s| {
                s.update_run_node_if_epoch(
                    &nid_done,
                    command_epoch,
                    status,
                    Some(&combined_db),
                    Some(exit_code),
                    None,
                    None,
                    err_code,
                )
            })
            .await?
            .into_applied()
            .ok_or_else(|| RpcError::new(ErrorCode::Conflict, "stale workflow command result"))?;
        self.emit(PushEvent::RunDelta(RunDeltaEvent {
            run_id: run.id.clone(),
            node_id: node.id.clone(),
            thread_id: run.thread_id.clone(),
            agent_id: None,
            chunk: combined.clone(),
            done: true,
        }));
        self.emit(PushEvent::RunNodeUpdated(done_node));

        Ok(CommandNodeOutcome {
            exit_code,
            stdout,
            stderr,
            combined,
            success,
        })
    }
}
