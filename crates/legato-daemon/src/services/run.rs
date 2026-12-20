use std::path::PathBuf;
use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    AgentSelection, EntityReference, ErrorCode, FuseStrategy, IsolationMode, LivingPlanDraft,
    LivingPlanStep, MessageRole, NodeKind, PushEvent, ReferenceKind, RpcError, RunCancelResult,
    RunCrossDiscussParams, RunDiscardCompareParams, RunDiscardCompareResult, RunFuseParams,
    RunFuseResult, RunHandoffContinueParams, RunInviteAgentParams, RunShape, RunStartParams,
    RunStartResult, WorkflowDef, WorkflowDeleteParams, WorkflowDeleteResult, WorkflowIssue,
    WorkflowListResult, WorkflowNode, WorkflowPlanParams, WorkflowRecord,
    WorkflowRenderYamlParams, WorkflowRenderYamlResult, WorkflowSaveParams, WorkflowSaveRepoParams,
    WorkflowSaveRepoResult, WorkflowTemplatesParams, WorkflowTemplatesResult,
    WorkflowValidateParams, WorkflowValidateResult, WorkflowValidation, WorktreeLeaseStatus,
};

use crate::execution::diff_hunks::{
    extract_file_diff_section, filter_unified_diff_by_hunks, parse_unified_diff,
};
use crate::execution::engine::RunEngine;
use crate::execution::isolation::{
    apply_patch_elastic, cleanup_worktree_path, verify_diff_in_staging_worktree,
};
use crate::execution::ledger::{
    append_negative_lesson_to_ledger, commit_compare_outcome_to_ledger,
};
use crate::infra::EventPublisher;
use crate::infra::workflows::{list_workflow_templates, next_cron_run_ms, save_repo_workflow};

/// Orchestrates user runs (single/compare/discuss/DAG), handoff continuation, fusion,
/// and declarative YAML workflow management.
#[derive(Debug, Clone)]
pub struct RunService {
    store: Store,
    publisher: EventPublisher,
    run_engine: Arc<RunEngine>,
}

impl RunService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher, run_engine: Arc<RunEngine>) -> Self {
        Self {
            store,
            publisher,
            run_engine,
        }
    }

    pub async fn start(&self, params: RunStartParams) -> Result<RunStartResult, RpcError> {
        self.run_engine.start_run(params).await
    }

    pub async fn cancel(&self, run_id: String) -> Result<RunCancelResult, RpcError> {
        let status = self.run_engine.cancel_run(&run_id).await?;
        Ok(RunCancelResult { run_id, status })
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
                thread_id: source_run.thread_id,
                prompt: dossier,
                shape: RunShape::Discuss,
                agents,
                isolation_mode: IsolationMode::ReadOnly,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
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
                thread_id: source_run.thread_id,
                prompt,
                shape: RunShape::Single,
                agents: vec![params.agent],
                isolation_mode: source_run.isolation_mode,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            })
            .await
    }

    pub async fn fuse(&self, params: RunFuseParams) -> Result<RunFuseResult, RpcError> {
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

        match params.strategy {
            FuseStrategy::AdoptCandidate => {
                // Resolve exact target patch by `adopt_patch_id` OR `adopt_node_id` (NEVER default to patches[0]).
                let patch_id = if let Some(pid) = params.adopt_patch_id.filter(|s| !s.trim().is_empty()) {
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

                let (patch, apply_mode) = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = patch_id.clone();
                    let ws_c = ws_root.clone();
                    let (applied, mode) = tokio::task::spawn_blocking(move || {
                        apply_patch_elastic(&store, &pid, &ws_c)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    (applied, Some(mode))
                } else {
                    let p = self
                        .store
                        .run_read(move |s| s.get_patch(&patch_id))
                        .await
                        .map_err(RpcError::from)?;
                    (p, None)
                };

                // Fast-forward ThreadLedger with winner, append clean adopted summary message, and GC all candidate worktrees.
                if params.apply_immediately {
                    let files_list: Vec<String> =
                        patch.files_changed.iter().map(|f| f.path.clone()).collect();
                    let decision = format!("Adopted candidate patch '{}' ({})", patch.title, patch.summary);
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
                    let summary_msg = format!("已采纳方案 **{}**（{}）。", patch.title, patch.summary);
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
                    patch: Some(patch),
                    run: None,
                    apply_mode,
                    verify_log: None,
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
                        let candidate = store.get_patch(&pick.patch_id).map_err(RpcError::from)?;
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
                if params.verify_before_apply.unwrap_or(false)
                    || params
                        .instructions
                        .as_deref()
                        .is_some_and(|s| s.starts_with("verify:"))
                {
                    let verify_cmd = params
                        .instructions
                        .as_deref()
                        .and_then(|s| s.strip_prefix("verify:"))
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let home = self.run_engine.home_dir().to_path_buf();
                    let ws_c = ws_root.clone();
                    let slot_id = format!("mix_verify_{}", fused.id);
                    let diff_bytes = combined_diff.into_bytes();
                    let log = tokio::task::spawn_blocking(move || {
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
                        apply_patch_elastic(&store, &pid, &ws_c)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    let files_list: Vec<String> =
                        applied.files_changed.iter().map(|f| f.path.clone()).collect();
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
                        let candidate = store.get_patch(&pick.patch_id).map_err(RpcError::from)?;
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
                let verify_cmd = params
                    .instructions
                    .as_deref()
                    .and_then(|s| s.strip_prefix("verify:"))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let mut verify_log = None;
                if params.verify_before_apply.unwrap_or(true) {
                    let home = self.run_engine.home_dir().to_path_buf();
                    let ws_c = ws_root.clone();
                    let slot_id = format!("hunk_verify_{}", fused.id);
                    let diff_bytes = combined_diff.into_bytes();
                    let log = tokio::task::spawn_blocking(move || {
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
                        apply_patch_elastic(&store, &pid, &ws_c)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    let files_list: Vec<String> =
                        applied.files_changed.iter().map(|f| f.path.clone()).collect();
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
                let synthesizer = params.synthesizer.ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "agent_synthesize requires a synthesizer agent",
                    )
                })?;
                let run_id = params.source_run_id.clone();
                let (nodes, patches) = self
                    .store
                    .run_read(move |s| {
                        let nodes = s.list_run_nodes_for_run(&run_id)?;
                        let patches = s.list_patches_for_run(&run_id)?;
                        Ok((nodes, patches))
                    })
                    .await
                    .map_err(RpcError::from)?;

                let mut prompt = String::new();
                prompt.push_str("Synthesize the strongest unified solution from these candidate outputs, worktrees, and full diffs.\n\n");
                if let Some(inst) = &params.instructions
                    && !inst.trim().is_empty()
                {
                    prompt.push_str(&format!("Synthesis instructions: {}\n\n", inst.trim()));
                }
                for node in &nodes {
                    let wt_note = node
                        .worktree_path
                        .as_deref()
                        .map(|p| format!(" (read-only worktree: `{p}`)"))
                        .unwrap_or_default();
                    prompt.push_str(&format!("### {}{wt_note}\n{}\n\n", node.label, node.output_md));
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
                        permission_mode: None,
                        references: refs,
                        excluded_memory_ids: Vec::new(),
                        sandbox_auto_allow: Some(true),
                        auto_verify: Some(true),
                        verify_command: None,
                    })
                    .await?;
                Ok(RunFuseResult {
                    strategy: FuseStrategy::AgentSynthesize,
                    patch: None,
                    run: Some(started),
                    apply_mode: None,
                    verify_log: None,
                })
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
            .map(|r| format!("Discarded compare candidates for '{}': {r}", source_run.prompt.chars().take(80).collect::<String>()))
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

    async fn cleanup_compare_leases(
        &self,
        run_id: &str,
        adopted_node_id: Option<&str>,
    ) -> usize {
        let rid = run_id.to_owned();
        let leases = self
            .store
            .run_read(move |s| s.list_worktree_leases_for_run(&rid))
            .await
            .unwrap_or_default();
        let mut cleaned = 0usize;
        for lease in leases {
            let repo_root = PathBuf::from(&lease.repo_root);
            let wt_path = PathBuf::from(&lease.worktree_path);
            let _ = tokio::task::spawn_blocking(move || {
                cleanup_worktree_path(&repo_root, &wt_path);
            })
            .await;
            let next_status = if adopted_node_id.is_some()
                && lease.node_id.as_deref() == adopted_node_id
            {
                WorktreeLeaseStatus::Adopted
            } else {
                WorktreeLeaseStatus::Discarded
            };
            let lid = lease.id.clone();
            if let Ok(updated) = self
                .store
                .run_write(move |s| s.update_worktree_lease_status(&lid, next_status))
                .await
            {
                self.publisher.emit(PushEvent::WorktreeLeaseUpdated(updated));
                cleaned += 1;
            }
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

    /// Generate or revise a concise 3-5 step Living Plan draft from natural language (replaces broken `op: "auto"`).
    pub async fn workflow_plan_from_prompt(
        &self,
        params: WorkflowPlanParams,
    ) -> Result<LivingPlanDraft, RpcError> {
        let prompt = params.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "workflow planning prompt cannot be empty",
            ));
        }
        let title: String = prompt.chars().take(48).collect();
        let steps = vec![
            LivingPlanStep {
                id: "implement".to_owned(),
                label: "实现改动".to_owned(),
                kind: NodeKind::Agent,
                agent_id: Some("claude".to_owned()),
                deps: Vec::new(),
                prompt: Some(prompt.clone()),
                command: None,
                gate_prompt: None,
                read_only: false,
                on_fail_target: None,
            },
            LivingPlanStep {
                id: "verify".to_owned(),
                label: "运行检查与测试".to_owned(),
                kind: NodeKind::Command,
                agent_id: None,
                deps: vec!["implement".to_owned()],
                prompt: None,
                command: Some("git status --short".to_owned()),
                gate_prompt: None,
                read_only: false,
                on_fail_target: Some("implement".to_owned()),
            },
            LivingPlanStep {
                id: "review".to_owned(),
                label: "交叉代码审查".to_owned(),
                kind: NodeKind::Agent,
                agent_id: Some("codex".to_owned()),
                deps: vec!["verify".to_owned()],
                prompt: Some(
                    "Review the implementation diff and verification results for correctness and edge cases."
                        .to_owned(),
                ),
                command: None,
                gate_prompt: None,
                read_only: true,
                on_fail_target: None,
            },
            LivingPlanStep {
                id: "gate".to_owned(),
                label: "人工确认合入".to_owned(),
                kind: NodeKind::Gate,
                agent_id: None,
                deps: vec!["review".to_owned()],
                prompt: None,
                command: None,
                gate_prompt: Some("确认合入本次工作流产物到主工作区".to_owned()),
                read_only: true,
                on_fail_target: None,
            },
        ];

        let def = WorkflowDef {
            name: title.clone(),
            description: prompt,
            isolation: IsolationMode::WorktreeCow,
            nodes: steps
                .iter()
                .map(|s| WorkflowNode {
                    id: s.id.clone(),
                    kind: s.kind,
                    label: Some(s.label.clone()),
                    deps: s.deps.clone(),
                    agent: s.agent_id.clone(),
                    model: None,
                    prompt: s.prompt.clone(),
                    command: s.command.clone(),
                    gate_prompt: s.gate_prompt.clone(),
                    participants: Vec::new(),
                    on_fail: s.on_fail_target.as_ref().map(|target| {
                        legato_protocol::WorkflowRetryPolicy {
                            target_node_key: target.clone(),
                            max_retries: 2,
                            inject: vec!["stderr".to_owned(), "failing_tests".to_owned()],
                        }
                    }),
                })
                .collect(),
        };
        let yaml_source = def.to_yaml()?;

        Ok(LivingPlanDraft {
            id: params
                .existing_plan_id
                .unwrap_or_else(|| format!("plan_{}", chrono::Utc::now().timestamp_millis())),
            thread_id: params.thread_id,
            title,
            description: def.description,
            steps,
            yaml_source,
            based_on_habit: None,
            created_at: chrono::Utc::now().timestamp_millis(),
        })
    }

    pub fn workflow_validate(&self, params: WorkflowValidateParams) -> WorkflowValidateResult {
        match WorkflowDef::from_yaml(&params.yaml_source) {
            Ok(def) => {
                let validation = def.validate();
                WorkflowValidateResult {
                    parsed: Some(def),
                    validation,
                }
            }
            Err(err) => WorkflowValidateResult {
                parsed: None,
                validation: WorkflowValidation {
                    valid: false,
                    topological_order: Vec::new(),
                    issues: vec![WorkflowIssue {
                        code: err.code,
                        node_id: None,
                        detail: err.detail,
                    }],
                },
            },
        }
    }

    pub async fn workflow_save(
        &self,
        params: WorkflowSaveParams,
    ) -> Result<WorkflowRecord, RpcError> {
        let def = WorkflowDef::from_yaml(&params.yaml_source)?;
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
}
