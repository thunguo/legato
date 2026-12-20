use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::Mutex;
use tokio::task::JoinSet;

use legato_db::Store;
use legato_protocol::{
    AgentSelection, EntityReference, ErrorCode, FuseStrategy, IsolationMode, PushEvent,
    ReferenceKind, RpcError, RunCancelResult, RunCrossDiscussParams, RunFuseParams, RunFuseResult,
    RunHandoffContinueParams, RunInviteAgentParams, RunShape, RunStartParams, RunStartResult,
    WorkflowDef, WorkflowIssue, WorkflowListResult, WorkflowRecord, WorkflowRenderYamlParams,
    WorkflowRenderYamlResult, WorkflowSaveParams, WorkflowSaveRepoParams, WorkflowSaveRepoResult,
    WorkflowTemplatesParams, WorkflowTemplatesResult, WorkflowValidateParams,
    WorkflowValidateResult, WorkflowValidation,
};

use crate::execution::diff_hunks::extract_file_diff_section;
use crate::execution::engine::RunEngine;
use crate::execution::isolation::apply_patch_to_workspace;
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

    pub async fn start(&self, mut params: RunStartParams) -> Result<RunStartResult, RpcError> {
        let input = params.title_input.take();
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
                title_input: None,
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
                title_input: None,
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
                let patch_id = params.adopt_patch_id.ok_or_else(|| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        "adopt_candidate requires adopt_patch_id",
                    )
                })?;
                let patch = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = patch_id.clone();
                    let applied = tokio::task::spawn_blocking(move || {
                        apply_patch_to_workspace(&store, &pid, &ws_root)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    applied
                } else {
                    self.store
                        .run_read(move |s| s.get_patch(&patch_id))
                        .await
                        .map_err(RpcError::from)?
                };
                Ok(RunFuseResult {
                    strategy: FuseStrategy::AdoptCandidate,
                    patch: Some(patch),
                    run: None,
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
                let fused = tokio::task::spawn_blocking(move || {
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
                    store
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
                        .map_err(RpcError::from)
                })
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                self.publisher.emit(PushEvent::PatchUpdated(fused.clone()));

                let final_patch = if params.apply_immediately {
                    let store = self.store.clone();
                    let pid = fused.id.clone();
                    let applied = tokio::task::spawn_blocking(move || {
                        apply_patch_to_workspace(&store, &pid, &ws_root)
                    })
                    .await
                    .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
                    self.publisher
                        .emit(PushEvent::PatchUpdated(applied.clone()));
                    applied
                } else {
                    fused
                };

                Ok(RunFuseResult {
                    strategy: FuseStrategy::MixByFile,
                    patch: Some(final_patch),
                    run: None,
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
                prompt.push_str("Synthesize the strongest unified solution from these candidate outputs and patches.\n\n");
                if let Some(inst) = &params.instructions
                    && !inst.trim().is_empty()
                {
                    prompt.push_str(&format!("Synthesis instructions: {}\n\n", inst.trim()));
                }
                for node in &nodes {
                    let excerpt: String = node.output_md.chars().take(800).collect();
                    prompt.push_str(&format!("### {}\n{}\n\n", node.label, excerpt));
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
                        title_input: None,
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
                    })
                    .await?;
                Ok(RunFuseResult {
                    strategy: FuseStrategy::AgentSynthesize,
                    patch: None,
                    run: Some(started),
                })
            }
        }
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
