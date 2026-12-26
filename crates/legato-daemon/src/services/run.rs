use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::task::JoinSet;

use legato_db::Store;
use legato_protocol::{
    AgentSelection, CompareJudgeCandidate, CompareJudgeResult, DiscussionAddParticipantParams,
    DiscussionConvergeParams, DiscussionDecideTradeoffParams, DiscussionDetailResult,
    DiscussionInterjectParams, DiscussionRoom, EntityReference, ErrorCode, FinishItem,
    FuseStrategy, IsolationMode, LivingPlanDraft, MessageRole, PushEvent, ReferenceKind,
    RoomMessage, RpcError, RunCancelResult, RunCompareJudgeParams, RunCrossDiscussParams,
    RunDiscardCompareParams, RunDiscardCompareResult, RunEscalateCompareParams, RunFuseParams,
    RunFuseResult, RunHandoffContinueParams, RunInviteAgentParams, RunReverifyCompareParams,
    RunShape, RunStartParams, RunStartResult, RunSteerParams, RunSteerResult, VerificationStatus,
    WorkflowDef, WorkflowDeleteParams, WorkflowDeleteResult, WorkflowIssue, WorkflowListResult,
    WorkflowPlanParams, WorkflowRecord, WorkflowRenderYamlParams, WorkflowRenderYamlResult,
    WorkflowResumeParams, WorkflowSaveParams, WorkflowSaveRepoParams, WorkflowSaveRepoResult,
    WorkflowTemplatesParams, WorkflowTemplatesResult, WorkflowValidateParams,
    WorkflowValidateResult, WorkflowValidation, WorktreeLeaseRecord, WorktreeLeaseStatus,
};

use crate::execution::diff_hunks::{
    extract_file_diff_section, filter_unified_diff_by_hunks, parse_unified_diff,
};
use crate::execution::engine::RunEngine;
use crate::execution::engine::detect_fastest_verify_command;
use crate::execution::isolation::{
    cleanup_worktree_path, verify_diff_in_staging_worktree,
};
use crate::execution::ledger::{
    append_negative_lesson_to_ledger, commit_compare_outcome_to_ledger,
};
use crate::infra::EventPublisher;
use crate::infra::workflows::{list_workflow_templates, next_cron_run_ms, save_repo_workflow};
use crate::services::ThreadService;

/// Orchestrates user runs (single/compare/discuss/DAG), handoff continuation, fusion,
/// and declarative YAML workflow management.
#[derive(Debug)]
pub struct RunService {
    store: Store,
    publisher: EventPublisher,
    run_engine: Arc<RunEngine>,
    threads: Arc<ThreadService>,
    title_tasks: Mutex<Option<JoinSet<()>>>,
}

impl RunService {
    #[must_use]
    pub fn new(
        store: Store,
        publisher: EventPublisher,
        run_engine: Arc<RunEngine>,
        threads: Arc<ThreadService>,
    ) -> Self {
        Self {
            store,
            publisher,
            run_engine,
            threads,
            title_tasks: Mutex::new(Some(JoinSet::new())),
        }
    }

    pub async fn start(&self, params: RunStartParams) -> Result<RunStartResult, RpcError> {
        let input = params.title_input.clone();
        let (result, first_user) = self.run_engine.start_with_first_message(params).await?;
        if first_user
            && result.run.shape != RunShape::Dag
            && result.run.workflow_def_id.is_none()
            && let Some(input) = input
            && let Some(tasks) = self.title_tasks.lock().await.as_mut()
        {
            while tasks.try_join_next().is_some() {}
            let threads = Arc::clone(&self.threads);
            let thread_id = result.run.thread_id.clone();
            tasks.spawn(async move {
                threads.auto_generate_title(thread_id, input).await;
            });
        }
        Ok(result)
    }

    pub(crate) async fn admission_changed(&self) {
        self.run_engine.resources().changed().await;
    }

    pub(crate) async fn reconcile_queued_runs(&self, now_ms: i64) -> legato_protocol::ResourceGuardSnapshot {
        self.run_engine.reconcile_queued_runs(now_ms).await;
        self.run_engine.resource_guard_snapshot().await
    }

    pub(crate) async fn stop_title_tasks(&self) {
        let pending = self.title_tasks.lock().await.take();
        if let Some(mut tasks) = pending {
            tasks.shutdown().await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_for_titles(&self) -> Result<(), tokio::task::JoinError> {
        if let Some(tasks) = self.title_tasks.lock().await.as_mut() {
            while let Some(done) = tasks.join_next().await {
                done?;
            }
        }
        Ok(())
    }

    pub async fn resume(&self, run_id: String) -> Result<RunStartResult, RpcError> {
        self.run_engine.resume_interrupted(run_id).await
    }

    pub async fn cancel(&self, run_id: String) -> Result<RunCancelResult, RpcError> {
        let status = self.run_engine.cancel_run(&run_id).await?;
        Ok(RunCancelResult { run_id, status })
    }

    pub async fn steer(&self, params: RunSteerParams) -> Result<RunSteerResult, RpcError> {
        self.run_engine
            .steer_run(&params.run_id, &params.text)
            .await
    }

    pub async fn discussion_get(&self, room_id: &str) -> Result<DiscussionDetailResult, RpcError> {
        self.run_engine.get_discussion_detail(room_id).await
    }

    pub async fn discussion_interject(
        &self,
        params: DiscussionInterjectParams,
    ) -> Result<RoomMessage, RpcError> {
        self.run_engine.interject_discussion(params).await
    }

    pub async fn discussion_converge(
        &self,
        params: DiscussionConvergeParams,
    ) -> Result<DiscussionRoom, RpcError> {
        self.run_engine.converge_discussion(params).await
    }

    pub async fn discussion_decide_tradeoff(
        &self,
        params: DiscussionDecideTradeoffParams,
    ) -> Result<DiscussionRoom, RpcError> {
        self.run_engine.decide_discussion_tradeoff(params).await
    }

    pub async fn discussion_add_participant(
        &self,
        params: DiscussionAddParticipantParams,
    ) -> Result<DiscussionRoom, RpcError> {
        self.run_engine.add_discussion_participant(params).await
    }

    pub async fn escalate_compare(
        &self,
        params: RunEscalateCompareParams,
    ) -> Result<RunStartResult, RpcError> {
        self.run_engine.escalate_single_to_compare(params).await
    }

    pub async fn reverify_compare(
        &self,
        params: RunReverifyCompareParams,
    ) -> Result<WorktreeLeaseRecord, RpcError> {
        self.run_engine.reverify_compare_lease(params).await
    }

    pub async fn handoff_continue(
        &self,
        params: RunHandoffContinueParams,
    ) -> Result<RunStartResult, RpcError> {
        self.run_engine.handoff_continue(params).await
    }

    pub async fn cross_discuss(
        &self,
        params: RunCrossDiscussParams,
    ) -> Result<RunStartResult, RpcError> {
        let run_id = params.source_run_id.clone();
        let (source_run, source_nodes, source_patches) = self
            .store
            .run_read(move |s| {
                let source_run = s.get_run(&run_id)?;
                let source_nodes = s.list_run_nodes_for_run(&run_id)?;
                let source_patches = s.list_patches_for_run(&run_id)?;
                Ok((source_run, source_nodes, source_patches))
            })
            .await
            .map_err(RpcError::from)?;

        let agents = if !params.agents.is_empty() {
            params.agents
        } else {
            source_nodes
                .iter()
                .filter_map(|n| {
                    n.agent_id.as_ref().map(|aid| AgentSelection {
                        agent_id: aid.clone(),
                        model: n.model.clone(),
                        reasoning_effort: None,
                        role_tag: Some(n.label.clone()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    })
                })
                .collect()
        };

        let mut dossier = String::new();
        dossier.push_str("Cross-critique the independent candidate solutions below, identify concrete pros/cons, and converge on the strongest plan.\n\n");
        if let Some(focus) = &params.focus_prompt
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

        self.run_engine
            .start_run(RunStartParams {
                board_enabled: None,
                drawing: None,
                title_input: None,
                thread_id: source_run.thread_id,
                prompt: dossier,
                shape: RunShape::Discuss,
                agents,
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: refs,
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            })
            .await
    }

    pub async fn invite_agent(
        &self,
        params: RunInviteAgentParams,
    ) -> Result<RunStartResult, RpcError> {
        let run_id = params.source_run_id.clone();
        let source_run = self
            .store
            .run_read(move |s| s.get_run(&run_id))
            .await
            .map_err(RpcError::from)?;
        let prompt = params
            .prompt
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| source_run.prompt.clone());
        self.run_engine
            .start_run(RunStartParams {
                board_enabled: None,
                drawing: None,
                title_input: None,
                thread_id: source_run.thread_id,
                prompt,
                shape: RunShape::Single,
                agents: vec![params.agent],
                isolation_mode: source_run.isolation_mode,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            })
            .await
    }

    // A candidate must belong to the requested run. Otherwise its stored policy
    // scope could differ from the workspace where its bytes will be applied.
    fn checked_candidate(
        store: &Store,
        patch_id: &str,
        run_id: &str,
        thread_id: &str,
    ) -> Result<legato_protocol::Patch, legato_db::DbError> {
        let patch = store.get_patch(patch_id)?;
        if patch.run_id != run_id || patch.thread_id != thread_id {
            return Err(legato_db::DbError::Invalid(
                "candidate patch does not belong to source run".into(),
            ));
        }
        Ok(patch)
    }

    pub async fn force_merge(
        &self,
        params: legato_protocol::ForceMergeParams,
    ) -> Result<legato_protocol::Patch, RpcError> {
        let id = params.patch_id.clone();
        let (patch, root) = self
            .store
            .run_read(move |s| {
                let patch = s.get_patch(&id)?;
                let thread = s.get_thread(&patch.thread_id)?;
                Ok((
                    patch,
                    PathBuf::from(s.get_workspace(&thread.workspace_id)?.root_path),
                ))
            })
            .await?;
        if params.adopt_candidate {
            if !params.hunk_ids.is_empty() {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "adoption requires the entire candidate",
                ));
            }
            let result = self
                .fuse_inner(
                    RunFuseParams {
                        source_run_id: patch.run_id,
                        adopt_patch_id: Some(patch.id),
                        apply_immediately: true,
                        ..Default::default()
                    },
                    Some(params.token),
                )
                .await?;
            return result
                .patch
                .ok_or_else(|| RpcError::new(ErrorCode::InternalError, "missing adopted patch"));
        }
        let store = self.store.clone();
        let (applied, _) = tokio::task::spawn_blocking(move || {
            crate::execution::isolation::merge_queue::apply_candidate(
                &store,
                &patch.id,
                &root,
                &params.hunk_ids,
                false,
                Some(&params.token),
            )
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::InternalError, e.to_string()))??;
        self.publisher
            .emit(PushEvent::PatchUpdated(applied.clone()));
        Ok(applied)
    }

    pub async fn fuse(&self, params: RunFuseParams) -> Result<RunFuseResult, RpcError> {
        self.fuse_inner(params, None).await
    }

    async fn fuse_inner(
        &self,
        params: RunFuseParams,
        force: Option<String>,
    ) -> Result<RunFuseResult, RpcError> {
        let run_id = params.source_run_id.clone();
        let (source_run, ws_root) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&run_id)?;
                let thread = s.get_thread(&run.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((run, PathBuf::from(ws.root_path)))
            })
            .await
            .map_err(RpcError::from)?;

        if force.is_some() && source_run.shape != RunShape::Compare {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "adoption requires a Compare run",
            ));
        }
        let merge_command = params
            .instructions
            .as_deref()
            .and_then(|s| s.strip_prefix("verify:"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        match params.strategy {
            FuseStrategy::AdoptCandidate => {
                // Resolve exact target patch by `adopt_patch_id` OR `adopt_node_id` (NEVER default to patches[0]).
                let patch_id = if let Some(pid) =
                    params.adopt_patch_id.filter(|s| !s.trim().is_empty())
                {
                    pid
                } else if let Some(nid) = params.adopt_node_id.filter(|s| !s.trim().is_empty()) {
                    let rid_p = source_run.id.clone();
                    let patches = self
                        .store
                        .run_read(move |s| s.list_patches_for_run(&rid_p))
                        .await
                        .map_err(RpcError::from)?;
                    patches
                        .into_iter()
                        .find(|p| p.node_id.as_deref() == Some(nid.as_str()))
                        .map(|p| p.id)
                        .ok_or_else(|| {
                            RpcError::new(
                                ErrorCode::NotFound,
                                format!("no patch found for candidate node '{nid}'"),
                            )
                        })?
                } else {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "adopt_candidate requires adopt_patch_id or adopt_node_id",
                    ));
                };

                let rid = source_run.id.clone();
                let tid = source_run.thread_id.clone();
                let candidate = self
                    .store
                    .run_read(move |s| Self::checked_candidate(s, &patch_id, &rid, &tid))
                    .await
                    .map_err(RpcError::from)?;
                let (patch, apply_mode) = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = candidate.id.clone();
                    let ws_c = ws_root.clone();
                    let (applied, mode) = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::merge_queue::apply_candidate_with_command(
                            &store,
                            &pid,
                            &ws_c,
                            &[],
                            true,
                            force.as_deref(),
                            merge_command.as_deref(),
                        )
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    (applied, Some(mode))
                } else {
                    (candidate, None)
                };

                // Fast-forward ThreadLedger with winner, append clean adopted summary message, and GC all candidate worktrees.
                if params.apply_immediately {
                    let files_list: Vec<String> =
                        patch.files_changed.iter().map(|f| f.path.clone()).collect();
                    let decision = format!(
                        "Adopted candidate patch '{}' ({})",
                        patch.title, patch.summary
                    );
                    if let Some(ledger) = commit_compare_outcome_to_ledger(
                        &self.store,
                        &source_run.thread_id,
                        &source_run.id,
                        &decision,
                        &files_list,
                        &ws_root,
                    )
                    .await
                    {
                        self.publisher.emit(PushEvent::ThreadLedgerUpdated(ledger));
                    }
                    let tid_m = source_run.thread_id.clone();
                    let rid_m = source_run.id.clone();
                    let summary_msg =
                        format!("已采纳方案 **{}**（{}）。", patch.title, patch.summary);
                    if let Ok(msg) = self
                        .store
                        .run_write(move |s| {
                            s.append_message(
                                &tid_m,
                                Some(&rid_m),
                                None,
                                MessageRole::Assistant,
                                None,
                                &summary_msg,
                            )
                        })
                        .await
                    {
                        self.publisher.emit(PushEvent::MessageCreated(msg));
                    }
                    self.cleanup_compare_leases(&source_run.id, patch.node_id.as_deref())
                        .await;
                }

                Ok(RunFuseResult {
                    strategy: FuseStrategy::AdoptCandidate,
                    verify_log: patch.verification_log.clone(),
                    patch: Some(patch),
                    run: None,
                    apply_mode,
                })
            }
            FuseStrategy::MixByFile => {
                if params.file_picks.is_empty() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "mix_by_file requires at least one file pick",
                    ));
                }
                let picks = params.file_picks;
                let source_run_id = source_run.id.clone();
                let source_thread_id = source_run.thread_id.clone();
                let store = self.store.clone();
                let (fused, combined_diff) = tokio::task::spawn_blocking(move || {
                    let mut combined_diff = String::new();
                    let mut summaries = Vec::new();
                    for pick in &picks {
                        let candidate = Self::checked_candidate(
                            &store,
                            &pick.patch_id,
                            &source_run_id,
                            &source_thread_id,
                        )?;
                        let bytes = store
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
                    let patch = store
                        .create_patch(
                            &source_run_id,
                            None,
                            &source_thread_id,
                            &format!("Fused Patch ({} files)", summaries.len()),
                            &format!("Mixed {} file(s) from candidate patches", summaries.len()),
                            None,
                            None,
                            None,
                            &combined_diff,
                            &summaries,
                        )
                        .map_err(RpcError::from)?;
                    Ok((patch, combined_diff))
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.publisher.emit(PushEvent::PatchUpdated(fused.clone()));

                let mut verify_log = None;
                if !params.apply_immediately
                    && (params.verify_before_apply.unwrap_or(false) || merge_command.is_some())
                {
                    let verify_cmd_override = params
                        .instructions
                        .as_deref()
                        .and_then(|s| s.strip_prefix("verify:"))
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let verify_cmd = detect_fastest_verify_command(&ws_root, verify_cmd_override);
                    let home = self.run_engine.home_dir().to_path_buf();
                    let ws_c = ws_root.clone();
                    let slot_id = format!("mix_verify_{}", fused.id);
                    let diff_bytes = combined_diff.into_bytes();
                    let store = self.store.clone();
                    let patch = fused.clone();
                    let log = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::patch_apply::enforce_diff_policy(
                            &store,
                            &patch.thread_id,
                            &patch.run_id,
                            &ws_c,
                            &diff_bytes,
                        )?;
                        verify_diff_in_staging_worktree(
                            &home,
                            &ws_c,
                            &slot_id,
                            &diff_bytes,
                            verify_cmd.as_deref(),
                        )
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    verify_log = Some(log);
                }

                let (final_patch, apply_mode) = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = fused.id.clone();
                    let ws_c = ws_root.clone();
                    let (applied, mode) = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::merge_queue::apply_candidate_with_command(
                            &store,
                            &pid,
                            &ws_c,
                            &[],
                            true,
                            None,
                            merge_command.as_deref(),
                        )
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    verify_log = applied.verification_log.clone();
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    let files_list: Vec<String> = applied
                        .files_changed
                        .iter()
                        .map(|f| f.path.clone())
                        .collect();
                    if let Some(ledger) = commit_compare_outcome_to_ledger(
                        &self.store,
                        &source_run.thread_id,
                        &source_run.id,
                        &format!("Applied mixed patch ({})", applied.summary),
                        &files_list,
                        &ws_root,
                    )
                    .await
                    {
                        self.publisher.emit(PushEvent::ThreadLedgerUpdated(ledger));
                    }
                    self.cleanup_compare_leases(&source_run.id, None).await;
                    (applied, Some(mode))
                } else {
                    (fused, None)
                };

                Ok(RunFuseResult {
                    strategy: FuseStrategy::MixByFile,
                    patch: Some(final_patch),
                    run: None,
                    apply_mode,
                    verify_log,
                })
            }
            FuseStrategy::MixByHunk => {
                if params.hunk_picks.is_empty() {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "mix_by_hunk requires at least one hunk pick",
                    ));
                }
                let picks = params.hunk_picks;
                let source_run_id = source_run.id.clone();
                let source_thread_id = source_run.thread_id.clone();
                let store = self.store.clone();
                let (fused, combined_diff) = tokio::task::spawn_blocking(move || {
                    let mut combined_diff = String::new();
                    for pick in &picks {
                        let candidate = Self::checked_candidate(
                            &store,
                            &pick.patch_id,
                            &source_run_id,
                            &source_thread_id,
                        )?;
                        let bytes = store
                            .get_blob(&candidate.diff_blob_hash)
                            .map_err(RpcError::from)?;
                        let diff_str = String::from_utf8_lossy(&bytes);
                        let part = if pick.hunk_ids.is_empty() {
                            extract_file_diff_section(&diff_str, &pick.file_path)
                                .map(|(s, _)| s)
                                .unwrap_or_default()
                        } else {
                            filter_unified_diff_by_hunks(&diff_str, &pick.hunk_ids)
                        };
                        if part.trim().is_empty() {
                            return Err(RpcError::new(
                                ErrorCode::NotFound,
                                format!(
                                    "no matching hunks for '{}' in patch '{}'",
                                    pick.file_path, pick.patch_id
                                ),
                            ));
                        }
                        combined_diff.push_str(&part);
                        if !combined_diff.ends_with('\n') {
                            combined_diff.push('\n');
                        }
                    }
                    let parsed = parse_unified_diff(&combined_diff);
                    let summaries: Vec<legato_protocol::PatchFileSummary> = parsed
                        .into_iter()
                        .map(|f| legato_protocol::PatchFileSummary {
                            path: f.path,
                            additions: f.additions,
                            deletions: f.deletions,
                            status: f.status,
                        })
                        .collect();
                    let patch = store
                        .create_patch(
                            &source_run_id,
                            None,
                            &source_thread_id,
                            &format!("Hunk-Mixed Patch ({} files)", summaries.len()),
                            &format!("Surgical hunk mix across {} file(s)", summaries.len()),
                            None,
                            None,
                            None,
                            &combined_diff,
                            &summaries,
                        )
                        .map_err(RpcError::from)?;
                    Ok((patch, combined_diff))
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.publisher.emit(PushEvent::PatchUpdated(fused.clone()));

                // Always stage-verify surgical hunk mix in an isolated worktree before touching main workspace!
                let verify_cmd_override = params
                    .instructions
                    .as_deref()
                    .and_then(|s| s.strip_prefix("verify:"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let verify_cmd = detect_fastest_verify_command(&ws_root, verify_cmd_override);
                let mut verify_log = None;
                if !params.apply_immediately && params.verify_before_apply.unwrap_or(true) {
                    let home = self.run_engine.home_dir().to_path_buf();
                    let ws_c = ws_root.clone();
                    let slot_id = format!("hunk_verify_{}", fused.id);
                    let diff_bytes = combined_diff.into_bytes();
                    let store = self.store.clone();
                    let patch = fused.clone();
                    let log = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::patch_apply::enforce_diff_policy(
                            &store,
                            &patch.thread_id,
                            &patch.run_id,
                            &ws_c,
                            &diff_bytes,
                        )?;
                        verify_diff_in_staging_worktree(
                            &home,
                            &ws_c,
                            &slot_id,
                            &diff_bytes,
                            verify_cmd.as_deref(),
                        )
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    verify_log = Some(log);
                }

                let (final_patch, apply_mode) = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = fused.id.clone();
                    let ws_c = ws_root.clone();
                    let (applied, mode) = tokio::task::spawn_blocking(move || {
                        crate::execution::isolation::merge_queue::apply_candidate_with_command(
                            &store,
                            &pid,
                            &ws_c,
                            &[],
                            true,
                            None,
                            merge_command.as_deref(),
                        )
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    verify_log = applied.verification_log.clone();
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    let files_list: Vec<String> = applied
                        .files_changed
                        .iter()
                        .map(|f| f.path.clone())
                        .collect();
                    if let Some(ledger) = commit_compare_outcome_to_ledger(
                        &self.store,
                        &source_run.thread_id,
                        &source_run.id,
                        &format!("Applied hunk-mixed patch ({})", applied.summary),
                        &files_list,
                        &ws_root,
                    )
                    .await
                    {
                        self.publisher.emit(PushEvent::ThreadLedgerUpdated(ledger));
                    }
                    self.cleanup_compare_leases(&source_run.id, None).await;
                    (applied, Some(mode))
                } else {
                    (fused, None)
                };

                Ok(RunFuseResult {
                    strategy: FuseStrategy::MixByHunk,
                    patch: Some(final_patch),
                    run: None,
                    apply_mode,
                    verify_log,
                })
            }
            FuseStrategy::DiscardAll => {
                let res = self
                    .discard_compare(RunDiscardCompareParams {
                        source_run_id: source_run.id,
                        reason: params.instructions,
                    })
                    .await?;
                Ok(RunFuseResult {
                    strategy: FuseStrategy::DiscardAll,
                    patch: None,
                    run: None,
                    apply_mode: None,
                    verify_log: res.recorded_lesson,
                })
            }
            FuseStrategy::AgentSynthesize => {
                // D9: Zero-truncation verification-guided semantic fusion inside an independent Fusion Worktree.
                self.run_engine.execute_verified_fusion(params).await
            }
        }
    }

    /// Clean Discard of a Compare run (§5.3): destroy all candidate worktrees with zero main
    /// workspace changes and append a 1-line negative lesson to `ThreadLedger`.
    pub async fn discard_compare(
        &self,
        params: RunDiscardCompareParams,
    ) -> Result<RunDiscardCompareResult, RpcError> {
        let rid = params.source_run_id.clone();
        let (source_run, ws_root) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&rid)?;
                let thread = s.get_thread(&run.thread_id)?;
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((run, PathBuf::from(ws.root_path)))
            })
            .await
            .map_err(RpcError::from)?;

        let cleaned_leases = self.cleanup_compare_leases(&source_run.id, None).await;
        let lesson = params
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|r| {
                format!(
                    "Discarded compare candidates for '{}': {r}",
                    source_run.prompt.chars().take(80).collect::<String>()
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "Discarded all parallel compare candidates for '{}' — try a cleaner approach.",
                    source_run.prompt.chars().take(80).collect::<String>()
                )
            });
        if let Some(ledger) = append_negative_lesson_to_ledger(
            &self.store,
            &source_run.thread_id,
            &source_run.id,
            &lesson,
            &ws_root,
        )
        .await
        {
            self.publisher.emit(PushEvent::ThreadLedgerUpdated(ledger));
        }

        Ok(RunDiscardCompareResult {
            source_run_id: source_run.id,
            cleaned_leases,
            recorded_lesson: Some(lesson),
        })
    }

    async fn cleanup_compare_leases(&self, run_id: &str, adopted_node_id: Option<&str>) -> usize {
        let rid = run_id.to_owned();
        let leases = self
            .store
            .run_read(move |s| s.list_worktree_leases_for_run(&rid))
            .await
            .unwrap_or_default();
        let mut cleaned = 0usize;
        for lease in leases {
            // Quint invariant `ParkedOrFusingNeverReaped`: never delete or overwrite a lease
            // that is actively parked in a DiscussionRoom or executing Semantic Fusion.
            if matches!(
                lease.status,
                WorktreeLeaseStatus::ParkedInDiscuss | WorktreeLeaseStatus::Fusing
            ) {
                continue;
            }
            let next_status =
                if adopted_node_id.is_some() && lease.node_id.as_deref() == adopted_node_id {
                    WorktreeLeaseStatus::Adopted
                } else {
                    WorktreeLeaseStatus::Discarded
                };
            let lid = lease.id.clone();
            let expected_epoch = lease.lease_epoch;
            let cas = self
                .store
                .run_write(move |s| {
                    s.transition_worktree_lease_cas(
                        &lid,
                        Some(expected_epoch),
                        &[
                            WorktreeLeaseStatus::Running,
                            WorktreeLeaseStatus::AwaitingDecision,
                        ],
                        next_status,
                    )
                })
                .await;
            let Ok(legato_db::CasOutcome::Applied(updated)) = cas else {
                continue;
            };
            let repo_root = PathBuf::from(&lease.repo_root);
            let wt_path = PathBuf::from(&lease.worktree_path);
            let is_main_checkout = wt_path == repo_root
                || wt_path
                    .canonicalize()
                    .ok()
                    .zip(repo_root.canonicalize().ok())
                    .is_some_and(|(a, b)| a == b);
            if !is_main_checkout {
                let _ = tokio::task::spawn_blocking(move || {
                    cleanup_worktree_path(&repo_root, &wt_path);
                })
                .await;
            }
            self.publisher
                .emit(PushEvent::WorktreeLeaseUpdated(updated));
            cleaned += 1;
        }
        cleaned
    }

    pub async fn workflow_delete(
        &self,
        params: WorkflowDeleteParams,
    ) -> Result<WorkflowDeleteResult, RpcError> {
        let deleted = self
            .store
            .run_write(move |s| s.delete_workflow(&params.workflow_id))
            .await
            .map_err(RpcError::from)?;
        Ok(WorkflowDeleteResult { deleted })
    }

    /// Generate or revise a concise 3-5 step Living Plan draft from natural language (D10),
    /// adapted to project verification commands and personal `orchestration_pref` habits.
    pub async fn workflow_plan_from_prompt(
        &self,
        params: WorkflowPlanParams,
    ) -> Result<LivingPlanDraft, RpcError> {
        let tid = params.thread_id.clone();
        let (ws_root, habits) = self
            .store
            .run_read(move |s| {
                let ws_root = s
                    .get_thread(&tid)
                    .ok()
                    .and_then(|t| s.get_workspace(&t.workspace_id).ok())
                    .map(|w| PathBuf::from(w.root_path));
                let memories = s.list_orchestration_preferences().unwrap_or_default();
                let habits: Vec<String> = memories.into_iter().map(|m| m.content_md).collect();
                Ok((ws_root, habits))
            })
            .await
            .map_err(RpcError::from)?;

        let available_agents = self.run_engine.available_agent_ids();
        crate::execution::engine::planner::generate_living_plan_draft(
            self.run_engine.small_model(),
            &params,
            ws_root.as_deref(),
            &available_agents,
            &habits,
        )
        .await
    }

    pub async fn workflow_resume_from_node(
        &self,
        params: WorkflowResumeParams,
    ) -> Result<RunStartResult, RpcError> {
        self.run_engine.resume_workflow_from_node(params).await
    }

    fn workflow_root(&self, workspace_id: Option<&str>) -> Result<Option<PathBuf>, RpcError> {
        workspace_id
            .map(|id| {
                self.store
                    .get_workspace(id)
                    .map(|ws| PathBuf::from(ws.root_path))
            })
            .transpose()
            .map_err(RpcError::from)
    }

    pub fn workflow_validate(&self, params: WorkflowValidateParams) -> WorkflowValidateResult {
        let invalid = |err: RpcError| WorkflowValidation {
            valid: false,
            topological_order: Vec::new(),
            issues: vec![WorkflowIssue::error(err.code, None, err.detail)],
        };
        let def = match WorkflowDef::from_yaml(&params.yaml_source) {
            Ok(def) => def,
            Err(err) => {
                return WorkflowValidateResult {
                    parsed: None,
                    validation: invalid(err),
                };
            }
        };
        let workspace_id = params.workspace_id.as_deref();
        let validation = match self.workflow_root(workspace_id) {
            Ok(root) => crate::infra::validate_workflow_with_policy(
                &def,
                &crate::infra::PolicyEvaluator::new(self.store.clone()),
                workspace_id,
                root.as_deref(),
            ),
            Err(err) => invalid(err),
        };
        WorkflowValidateResult {
            parsed: Some(def),
            validation,
        }
    }

    fn validate_workflow_for_save(
        &self,
        yaml: &str,
        workspace_id: Option<&str>,
        root: Option<&std::path::Path>,
    ) -> Result<WorkflowDef, RpcError> {
        let def = WorkflowDef::from_yaml(yaml)?;
        let validation = crate::infra::validate_workflow_with_policy(
            &def,
            &crate::infra::PolicyEvaluator::new(self.store.clone()),
            workspace_id,
            root,
        );
        if !validation.valid {
            let detail = validation
                .issues
                .iter()
                .filter(|i| i.severity == legato_protocol::WorkflowIssueSeverity::Error)
                .map(|i| i.detail.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            return Err(RpcError::new(ErrorCode::WorkflowInvalid, detail));
        }
        Ok(def)
    }

    pub async fn workflow_save(
        &self,
        params: WorkflowSaveParams,
    ) -> Result<WorkflowRecord, RpcError> {
        let workspace_id = params.workspace_id.as_deref();
        let root = self.workflow_root(workspace_id)?;
        let def =
            self.validate_workflow_for_save(&params.yaml_source, workspace_id, root.as_deref())?;
        if let Some(cron) = &params.schedule_cron
            && !cron.trim().is_empty()
        {
            let _ = next_cron_run_ms(cron, chrono::Utc::now().timestamp_millis())?;
        }
        self.store
            .run_write(move |s| {
                s.save_workflow(
                    params.id.as_deref(),
                    params.workspace_id.as_deref(),
                    &def.name,
                    &def.description,
                    &params.yaml_source,
                    params.schedule_cron.as_deref(),
                    params.schedule_enabled,
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub fn workflow_render_yaml(
        &self,
        params: WorkflowRenderYamlParams,
    ) -> Result<WorkflowRenderYamlResult, RpcError> {
        let validation = params.workflow.validate();
        let yaml_source = params.workflow.to_yaml()?;
        Ok(WorkflowRenderYamlResult {
            yaml_source,
            validation,
        })
    }

    pub async fn workflow_templates(
        &self,
        params: WorkflowTemplatesParams,
    ) -> Result<WorkflowTemplatesResult, RpcError> {
        let ws_root = match params.workspace_id {
            Some(id) => self
                .store
                .run_read(move |s| s.get_workspace(&id))
                .await
                .ok()
                .map(|ws| PathBuf::from(ws.root_path)),
            None => None,
        };
        let templates =
            tokio::task::spawn_blocking(move || list_workflow_templates(ws_root.as_deref()))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?;
        Ok(WorkflowTemplatesResult { templates })
    }

    pub async fn workflow_save_repo(
        &self,
        params: WorkflowSaveRepoParams,
    ) -> Result<WorkflowSaveRepoResult, RpcError> {
        let wid = params.workspace_id.clone();
        let ws = self
            .store
            .run_read(move |s| s.get_workspace(&wid))
            .await
            .map_err(RpcError::from)?;
        let root = PathBuf::from(ws.root_path);
        self.validate_workflow_for_save(&params.yaml_source, Some(&ws.id), Some(&root))?;
        let slug = params.slug;
        let yaml = params.yaml_source;
        let (rel_path, workflow) =
            tokio::task::spawn_blocking(move || save_repo_workflow(&root, &slug, &yaml))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
        Ok(WorkflowSaveRepoResult { rel_path, workflow })
    }

    pub async fn workflow_list(&self) -> Result<WorkflowListResult, RpcError> {
        let workflows = self
            .store
            .run_read(Store::list_workflows)
            .await
            .map_err(RpcError::from)?;
        Ok(WorkflowListResult { workflows })
    }

    /// Independent read-only Compare Judge scoring every candidate patch + verification evidence
    /// with a recommended winner, confidence score, strengths/risks, and `finish_items`.
    pub async fn compare_judge(
        &self,
        params: RunCompareJudgeParams,
    ) -> Result<CompareJudgeResult, RpcError> {
        let rid = params.source_run_id.clone();
        let (run, nodes, patches, leases) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&rid)?;
                let nodes = s.list_run_nodes_for_run(&rid)?;
                let patches = s.list_patches_for_run(&rid)?;
                let leases = s.list_worktree_leases_for_run(&rid)?;
                Ok((run, nodes, patches, leases))
            })
            .await
            .map_err(RpcError::from)?;

        let mut dossier = format!("Task: {}\n\nCandidates:\n", run.prompt);
        let mut fallback_candidates: Vec<CompareJudgeCandidate> = Vec::new();
        let mut finish_items: Vec<FinishItem> = Vec::new();

        for node in &nodes {
            let lease = leases
                .iter()
                .find(|l| l.node_id.as_deref() == Some(node.id.as_str()));
            let patch = patches
                .iter()
                .find(|p| p.node_id.as_deref() == Some(node.id.as_str()));
            let v_status = lease
                .map(|l| l.verify_status)
                .or_else(|| patch.map(|p| p.verification_status))
                .unwrap_or(VerificationStatus::Pending);
            let files_count = patch.map_or(0, |p| p.files_changed.len());
            let (adds, dels) = patch.map_or((0u32, 0u32), |p| {
                p.files_changed.iter().fold((0u32, 0u32), |(a, d), f| {
                    (a.saturating_add(f.additions), d.saturating_add(f.deletions))
                })
            });
            let verify_log_tail: String = lease
                .and_then(|l| l.verify_log.as_deref())
                .or_else(|| patch.and_then(|p| p.verification_log.as_deref()))
                .unwrap_or("")
                .chars()
                .take(800)
                .collect();

            dossier.push_str(&format!(
                "- node_id={} label={} agent={} verify={:?} files={} +{} -{}\n  strategy: {}\n  verify_log: {}\n",
                node.id,
                node.label,
                node.agent_id.as_deref().unwrap_or("unknown"),
                v_status,
                files_count,
                adds,
                dels,
                lease
                    .and_then(|l| l.strategy_summary.as_deref())
                    .unwrap_or(""),
                verify_log_tail,
            ));

            let mut score: i32 = match v_status {
                VerificationStatus::Passed => 84,
                VerificationStatus::Pending
                | VerificationStatus::Running
                | VerificationStatus::Skipped => 62,
                VerificationStatus::Failed => 34,
            };
            if files_count > 0 && adds + dels <= 400 {
                score += 6;
            }
            let clamped = u8::try_from(score.clamp(5, 98)).unwrap_or(50);
            let mut strengths = Vec::new();
            let mut risks = Vec::new();
            match v_status {
                VerificationStatus::Passed => {
                    strengths.push("Automated verification passed cleanly".to_owned());
                }
                VerificationStatus::Failed => {
                    risks.push(
                        "Automated verification failed — inspect verify log before adopting"
                            .to_owned(),
                    );
                }
                _ => {
                    risks.push("Automated verification has not passed yet".to_owned());
                }
            }
            if files_count > 0 {
                strengths.push(format!("{files_count} file(s) changed (+{adds} / -{dels})"));
            } else {
                risks.push("No file changes captured in patch".to_owned());
            }

            fallback_candidates.push(CompareJudgeCandidate {
                node_id: node.id.clone(),
                label: node.label.clone(),
                agent_id: node
                    .agent_id
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned()),
                confidence_score: clamped,
                verdict: match v_status {
                    VerificationStatus::Passed => "recommended".to_owned(),
                    VerificationStatus::Failed => "needs_fix".to_owned(),
                    _ => "review".to_owned(),
                },
                strengths,
                risks,
            });
        }

        if fallback_candidates
            .iter()
            .all(|c| c.verdict != "recommended")
        {
            finish_items.push(FinishItem {
                id: "cmp_verify".to_owned(),
                label:
                    "Run verification on your preferred candidate before applying to main workspace"
                        .to_owned(),
                file_path: None,
                severity: "warn".to_owned(),
                done: false,
            });
        }

        #[derive(serde::Deserialize)]
        struct RawJudge {
            #[serde(default)]
            recommended_node_id: Option<String>,
            #[serde(default)]
            rationale: String,
            #[serde(default)]
            candidates: Vec<RawJudgeCand>,
            #[serde(default)]
            finish_items: Vec<String>,
        }
        #[derive(serde::Deserialize)]
        struct RawJudgeCand {
            node_id: String,
            #[serde(default)]
            confidence_score: u8,
            #[serde(default)]
            verdict: String,
            #[serde(default)]
            strengths: Vec<String>,
            #[serde(default)]
            risks: Vec<String>,
        }

        let sys = "You are an independent read-only software architect judging competing Compare candidates.\n\
                   Return strict JSON: {\"recommended_node_id\":\"...\",\"rationale\":\"...\",\"candidates\":[{\"node_id\":\"...\",\"confidence_score\":0-100,\"verdict\":\"recommended|review|needs_fix\",\"strengths\":[...],\"risks\":[...]}],\"finish_items\":[\"...\"]}";
        if let Ok(raw) = self
            .run_engine
            .small_model()
            .generate_json::<RawJudge>(sys, &dossier)
            .await
            && !raw.candidates.is_empty()
        {
            let mut merged = Vec::new();
            for fb in &fallback_candidates {
                if let Some(rc) = raw.candidates.iter().find(|c| c.node_id == fb.node_id) {
                    merged.push(CompareJudgeCandidate {
                        node_id: fb.node_id.clone(),
                        label: fb.label.clone(),
                        agent_id: fb.agent_id.clone(),
                        confidence_score: rc.confidence_score.clamp(1, 100),
                        verdict: if rc.verdict.is_empty() {
                            fb.verdict.clone()
                        } else {
                            rc.verdict.clone()
                        },
                        strengths: if rc.strengths.is_empty() {
                            fb.strengths.clone()
                        } else {
                            rc.strengths.clone()
                        },
                        risks: if rc.risks.is_empty() {
                            fb.risks.clone()
                        } else {
                            rc.risks.clone()
                        },
                    });
                } else {
                    merged.push(fb.clone());
                }
            }
            for (idx, item) in raw.finish_items.into_iter().enumerate() {
                if !item.trim().is_empty() {
                    finish_items.push(FinishItem {
                        id: format!("cmp_ai_{idx}"),
                        label: item,
                        file_path: None,
                        severity: "info".to_owned(),
                        done: false,
                    });
                }
            }
            return Ok(CompareJudgeResult {
                run_id: params.source_run_id,
                recommended_node_id: raw.recommended_node_id.or_else(|| {
                    merged
                        .iter()
                        .max_by_key(|c| c.confidence_score)
                        .map(|c| c.node_id.clone())
                }),
                rationale: raw.rationale,
                candidates: merged,
                finish_items,
                generated_by: "small_model".to_owned(),
            });
        }

        fallback_candidates.sort_by_key(|a| std::cmp::Reverse(a.confidence_score));
        let recommended = fallback_candidates.first().map(|c| c.node_id.clone());
        let rationale = fallback_candidates.first().map_or_else(
            || "No candidates found for this Compare run.".to_owned(),
            |top| {
                format!(
                    "{} leads with confidence {}/100 based on verification status and diff footprint.",
                    top.label, top.confidence_score
                )
            },
        );
        Ok(CompareJudgeResult {
            run_id: params.source_run_id,
            recommended_node_id: recommended,
            rationale,
            candidates: fallback_candidates,
            finish_items,
            generated_by: "deterministic_scoring".to_owned(),
        })
    }

    pub async fn subruns(
        &self,
        params: legato_protocol::RunSubrunsParams,
    ) -> Result<legato_protocol::RunSubrunsResult, RpcError> {
        let subruns = self
            .run_engine
            .list_subruns(params.parent_run_id, params.thread_id)
            .await?;
        Ok(legato_protocol::RunSubrunsResult { subruns })
    }

    pub async fn subrun_steer(
        &self,
        params: legato_protocol::RunSubrunSteerParams,
    ) -> Result<legato_protocol::RunSubrunSteerResult, RpcError> {
        self.run_engine
            .steer_subrun(&params.subrun_id, &params.prompt)
            .await
    }

    pub async fn subrun_cancel(
        &self,
        params: legato_protocol::RunSubrunCancelParams,
    ) -> Result<legato_protocol::RunSubrunCancelResult, RpcError> {
        self.run_engine.cancel_subrun(&params.subrun_id).await
    }

    pub async fn dag_rework(
        &self,
        params: legato_protocol::RunDagReworkParams,
    ) -> Result<RunStartResult, RpcError> {
        self.run_engine.rework_dag_node(params).await
    }

    pub async fn dag_borrow(
        &self,
        params: legato_protocol::RunDagBorrowParams,
    ) -> Result<legato_protocol::RunDagBorrowResult, RpcError> {
        self.run_engine.borrow_dag_for_chat(params).await
    }

    pub async fn dag_resume_after_chat(
        &self,
        params: legato_protocol::RunDagResumeAfterChatParams,
    ) -> Result<RunStartResult, RpcError> {
        self.run_engine.resume_dag_after_chat(params).await
    }

    pub async fn plan_comment_add(
        &self,
        params: legato_protocol::RunPlanCommentAddParams,
    ) -> Result<legato_protocol::PlanInlineComment, RpcError> {
        if params.comment.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "plan comment must not be empty",
            ));
        }
        self.store
            .run_write(move |s| {
                s.add_plan_comment(
                    &params.run_id,
                    &params.node_id,
                    params.line.max(1),
                    &params.quote,
                    params.comment.trim(),
                )
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn plan_comments_list(
        &self,
        params: legato_protocol::RunPlanCommentsListParams,
    ) -> Result<legato_protocol::RunPlanCommentsListResult, RpcError> {
        let comments = self
            .store
            .run_read(move |s| s.list_plan_comments(&params.run_id, params.node_id.as_deref()))
            .await
            .map_err(RpcError::from)?;
        Ok(legato_protocol::RunPlanCommentsListResult { comments })
    }

    pub fn workflow_rpi_template(
        &self,
        params: legato_protocol::WorkflowRpiTemplateParams,
    ) -> Result<legato_protocol::WorkflowRpiTemplateResult, RpcError> {
        let def = WorkflowDef::rpi_template(&params.prompt);
        let fingerprint = def
            .frozen_fingerprint
            .clone()
            .unwrap_or_else(|| def.compute_fingerprint());
        let yaml_source = def.to_yaml()?;
        Ok(legato_protocol::WorkflowRpiTemplateResult {
            yaml_source,
            fingerprint,
        })
    }

    /// Blocking `run.wait` primitive (zero polling!) driven by `EventPublisher::subscribe_durable`.
    pub async fn run_wait(
        &self,
        params: legato_protocol::RunWaitParams,
    ) -> Result<legato_protocol::RunWaitResult, RpcError> {
        let want_blocked = params
            .until
            .as_deref()
            .is_some_and(|u| u.eq_ignore_ascii_case("blocked"));
        let timeout =
            std::time::Duration::from_millis(params.timeout_ms.unwrap_or(120_000).min(600_000));
        let mut rx = self.publisher.subscribe_durable();

        let check_now = || {
            let rid = params.run_id.clone();
            let st = self.store.clone();
            async move {
                let run = st
                    .run_read(move |s| s.get_run(&rid))
                    .await
                    .map_err(RpcError::from)?;
                let terminal = matches!(
                    run.status,
                    legato_protocol::RunStatus::Succeeded
                        | legato_protocol::RunStatus::Failed
                        | legato_protocol::RunStatus::Cancelled
                );
                let mut blocked_id = None;
                if want_blocked {
                    let tid = run.thread_id.clone();
                    let rid2 = run.id.clone();
                    if let Ok(items) = st
                        .run_read(move |s| {
                            s.list_attention_items(&legato_protocol::AttentionListParams {
                                lane: Some(legato_protocol::AttentionLane::Actionable),
                                workspace_id: None,
                                thread_id: Some(tid),
                                status: None,
                                include_resolved: false,
                            })
                        })
                        .await
                    {
                        blocked_id = items
                            .into_iter()
                            .find(|i| i.run_id.as_deref() == Some(rid2.as_str()))
                            .map(|i| i.id);
                    }
                }
                Ok::<_, RpcError>((run, terminal, blocked_id))
            }
        };

        let (run, terminal, blocked_id) = check_now().await?;
        if terminal || blocked_id.is_some() {
            return Ok(legato_protocol::RunWaitResult {
                run,
                timed_out: false,
                blocked_attention_id: blocked_id,
            });
        }

        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let rid = params.run_id.clone();
                let latest = self
                    .store
                    .run_read(move |s| s.get_run(&rid))
                    .await
                    .map_err(RpcError::from)?;
                return Ok(legato_protocol::RunWaitResult {
                    run: latest,
                    timed_out: true,
                    blocked_attention_id: None,
                });
            }
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok((_, PushEvent::RunUpdated(r)))) if r.id == params.run_id => {
                    if matches!(
                        r.status,
                        legato_protocol::RunStatus::Succeeded
                            | legato_protocol::RunStatus::Failed
                            | legato_protocol::RunStatus::Cancelled
                    ) {
                        return Ok(legato_protocol::RunWaitResult {
                            run: r,
                            timed_out: false,
                            blocked_attention_id: None,
                        });
                    }
                }
                Ok(Ok((_, PushEvent::AttentionChanged(it))))
                    if want_blocked
                        && it.blocking
                        && it.run_id.as_deref() == Some(params.run_id.as_str())
                        && matches!(
                            it.status,
                            legato_protocol::AttentionStatus::Pending
                                | legato_protocol::AttentionStatus::NeedsRedo
                        ) =>
                {
                    let rid = params.run_id.clone();
                    let latest = self
                        .store
                        .run_read(move |s| s.get_run(&rid))
                        .await
                        .map_err(RpcError::from)?;
                    return Ok(legato_protocol::RunWaitResult {
                        run: latest,
                        timed_out: false,
                        blocked_attention_id: Some(it.id),
                    });
                }
                Ok(Ok(_)) => {}
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    let (r, term, bid) = check_now().await?;
                    if term || bid.is_some() {
                        return Ok(legato_protocol::RunWaitResult {
                            run: r,
                            timed_out: false,
                            blocked_attention_id: bid,
                        });
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) | Err(_) => {
                    let rid = params.run_id.clone();
                    let latest = self
                        .store
                        .run_read(move |s| s.get_run(&rid))
                        .await
                        .map_err(RpcError::from)?;
                    return Ok(legato_protocol::RunWaitResult {
                        run: latest,
                        timed_out: true,
                        blocked_attention_id: None,
                    });
                }
            }
        }
    }

    /// Trigger a scheduled Cron workflow run inside a fresh thread for the workspace.
    pub async fn trigger_scheduled_workflow(
        &self,
        wf: &WorkflowRecord,
        ws: &legato_protocol::Workspace,
    ) -> Result<RunStartResult, RpcError> {
        let ws_id = ws.id.clone();
        let title = format!("Scheduled: {}", wf.name);
        let thread = self
            .store
            .run_write(move |s| {
                s.create_thread(
                    &ws_id,
                    None,
                    &title,
                    legato_protocol::WorkspaceMode::Engineering,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::ThreadUpdated(thread.clone()));
        self.start(RunStartParams {
            board_enabled: None,
            drawing: None,
            thread_id: thread.id,
            prompt: if wf.description.trim().is_empty() {
                format!("Scheduled run of workflow '{}'", wf.name)
            } else {
                wf.description.clone()
            },
            title_input: None,
            shape: RunShape::Dag,
            isolation_mode: IsolationMode::WorktreeCow,
            permission_mode: Some(legato_protocol::PermissionMode::Ask),
            native_permission: None,
            smart_risk_assist: None,
            agents: Vec::new(),
            workflow_def_id: Some(wf.id.clone()),
            workflow_yaml: Some(wf.yaml_source.clone()),
            references: Vec::new(),
            excluded_memory_ids: Vec::new(),
            sandbox_auto_allow: Some(false),
            auto_verify: Some(true),
            verify_command: None,
        })
        .await
    }
}
