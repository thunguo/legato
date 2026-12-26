mod agent_node;
mod dag_gate;
mod discussion;
mod dispatch;
mod drain;
mod followup;
mod merge_join;
mod recovery;
pub(crate) use recovery::capture_interrupted_runs;
mod fusion;
pub use fusion::detect_fastest_verify_command;
pub(crate) use fusion::verify_in_dir_blocking;
pub mod planner;
pub mod resource_guard;
pub mod subrun;
mod summary;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use legato_db::Store;
use legato_protocol::{
    AgentBinding, AgentSelection, ErrorCode, IsolationMode, NativePermissionSelection, NodeKind,
    PermissionMode, PushEvent, RpcError, Run, RunHandoffContinueParams, RunNode, RunShape,
    RunStartParams, RunStartResult, RunStatus, RunSteerResult, SteerOutcome, ThreadQueueEvent,
    WorkflowDef, WorkflowNode,
};
use tokio::sync::{Mutex, mpsc, watch};

use crate::execution::AgentRegistry;
use crate::execution::routing::resolve_auto_route;
use crate::infra::runtime_contracts::RunCapabilityBridge;
use crate::infra::{AttentionBus, BudgetGuard, EventPublisher, SmallModel};

#[derive(Debug, Clone)]
pub(super) struct QueuedSupplementaryNote {
    note: String,
    agent_id: Option<String>,
    binding: Option<legato_protocol::AgentBinding>,
}

/// Shared execution-time context threaded through Single / Compare / Discuss / DAG execution.
#[derive(Debug, Clone)]
pub(super) struct RunExecutionContext {
    pub resuming: bool,
    pub cwd: PathBuf,
    pub workspace_label: String,
    pub workspace_id: String,
    pub references: Vec<legato_protocol::EntityReference>,
    pub excluded_memory_ids: Vec<String>,
    pub reasoning_map: HashMap<String, Option<String>>,
    pub binding_map: HashMap<String, Option<AgentBinding>>,
    pub native_permission_map: HashMap<String, Option<NativePermissionSelection>>,
    pub smart_risk_assist_map: HashMap<String, Option<bool>>,
    pub default_native_permission: Option<NativePermissionSelection>,
    pub default_smart_risk_assist: Option<bool>,
    pub explicit_legacy_permission: bool,
    pub auto_verify: bool,
    pub verify_command: Option<String>,
    pub dag_def: Option<WorkflowDef>,
    pub cancel_rx: watch::Receiver<bool>,
    /// Optional partial diff carried over from an interrupted `WorktreeCow` run on `handoff_continue`.
    pub seed_diff_bytes: Option<Vec<u8>>,
}

/// Live mid-run steer handle with compaction fence for race-free 4-outcome steering.
#[derive(Debug, Clone)]
pub(super) struct LiveSteerHandle {
    pub agent_id: String,
    pub tx: mpsc::UnboundedSender<String>,
    pub compacting: Arc<AtomicBool>,
}

#[derive(Debug)]
pub struct RunEngine {
    pub(super) store: Store,
    pub(super) agents: Arc<AgentRegistry>,
    pub(super) small_model: Arc<SmallModel>,
    pub(super) home_dir: PathBuf,
    pub(super) socket_path: PathBuf,
    pub(super) publisher: EventPublisher,
    pub(super) attention: Arc<AttentionBus>,
    pub(super) budget_guard: Arc<BudgetGuard>,
    pub(super) mcp_hub: Arc<dyn RunCapabilityBridge>,
    pub(super) resources: Arc<resource_guard::ResourceGuardState>,
    drain: drain::DrainState,
    pub(super) active_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    pub(super) active_steers: Mutex<HashMap<String, LiveSteerHandle>>,
    subrun_handles: Mutex<HashMap<String, subrun::SubRunLiveHandle>>,
    active_rooms: Mutex<HashMap<String, discussion::ActiveRoomHandle>>,
    dag_defs: Mutex<HashMap<String, WorkflowDef>>,
    pending_notes: Mutex<HashMap<String, Vec<QueuedSupplementaryNote>>>,
    pub(super) run_permissions: Mutex<HashMap<String, PermissionMode>>,
}

impl RunEngine {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        store: Store,
        agents: Arc<AgentRegistry>,
        small_model: Arc<SmallModel>,
        home_dir: PathBuf,
        socket_path: PathBuf,
        publisher: EventPublisher,
        attention: Arc<AttentionBus>,
        budget_guard: Arc<BudgetGuard>,
        mcp_hub: Arc<dyn RunCapabilityBridge>,
    ) -> Self {
        let limits = agents.orchestration().and_then(|o| o.concurrency_limits());
        Self {
            store,
            agents,
            small_model,
            home_dir,
            socket_path,
            publisher,
            attention,
            budget_guard,
            mcp_hub,
            resources: Arc::new(resource_guard::ResourceGuardState::with_limits(limits)),
            drain: drain::DrainState::default(),
            active_cancels: Mutex::new(HashMap::new()),
            active_steers: Mutex::new(HashMap::new()),
            subrun_handles: Mutex::new(HashMap::new()),
            active_rooms: Mutex::new(HashMap::new()),
            dag_defs: Mutex::new(HashMap::new()),
            pending_notes: Mutex::new(HashMap::new()),
            run_permissions: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn resources(&self) -> &Arc<resource_guard::ResourceGuardState> {
        &self.resources
    }

    pub async fn resource_guard_snapshot(&self) -> legato_protocol::ResourceGuardSnapshot {
        self.resources.snapshot().await
    }

    #[must_use]
    pub fn home_dir(&self) -> &std::path::Path {
        &self.home_dir
    }

    #[must_use]
    pub fn available_agent_ids(&self) -> Vec<String> {
        self.agents.list().into_iter().map(|a| a.id).collect()
    }

    #[must_use]
    pub fn small_model(&self) -> &Arc<SmallModel> {
        &self.small_model
    }

    pub(super) fn uses_mock_only_agents(&self) -> bool {
        !self.agents.is_live_cli_enabled()
    }

    pub(super) async fn permission_mode_for_run(
        &self,
        run_id: &str,
        isolation: IsolationMode,
    ) -> PermissionMode {
        if isolation == IsolationMode::ReadOnly {
            return PermissionMode::ReadOnly;
        }
        self.run_permissions
            .lock()
            .await
            .get(run_id)
            .copied()
            .unwrap_or(PermissionMode::Ask)
    }

    /// Queue a supplementary user note that could not be carried inline in the protocol response.
    /// If the thread has no active run, dispatches immediately as the next user message; otherwise
    /// dispatches automatically as soon as the current run finishes.
    pub async fn enqueue_supplementary_note(
        self: &Arc<Self>,
        thread_id: &str,
        note: String,
        agent_id: Option<String>,
        binding: Option<legato_protocol::AgentBinding>,
    ) {
        let trimmed = note.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let tid = thread_id.to_owned();
        let thread_busy = self
            .store
            .run_read(move |s| s.get_thread(&tid))
            .await
            .ok()
            .and_then(|t| t.active_run_id)
            .is_some();
        if thread_busy {
            self.pending_notes
                .lock()
                .await
                .entry(thread_id.to_owned())
                .or_default()
                .push(QueuedSupplementaryNote {
                    note: trimmed,
                    agent_id,
                    binding,
                });
        } else {
            self.dispatch_supplementary_note(thread_id.to_owned(), trimmed, agent_id, binding)
                .await;
        }
    }

    fn dispatch_supplementary_note(
        self: &Arc<Self>,
        thread_id: String,
        note: String,
        agent_id: Option<String>,
        binding: Option<legato_protocol::AgentBinding>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let engine = Arc::clone(self);
        Box::pin(async move {
            let agents = match agent_id {
                Some(aid) if !aid.trim().is_empty() => vec![AgentSelection {
                    agent_id: aid,
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Supplementary Note".to_owned()),
                    binding_override: binding,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                _ => Vec::new(),
            };
            let _ = engine
                .start_run(RunStartParams {
                    board_enabled: None,
                    drawing: None,
                    title_input: None,
                    thread_id,
                    prompt: note,
                    shape: RunShape::Single,
                    agents,
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    native_permission: None,
                    smart_risk_assist: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                    sandbox_auto_allow: None,
                    auto_verify: None,
                    verify_command: None,
                })
                .await;
        })
    }

    pub(super) async fn drain_queued_notes_for_thread(self: &Arc<Self>, thread_id: &str) {
        let queued = self.pending_notes.lock().await.remove(thread_id);
        let Some(notes) = queued else {
            return;
        };
        if notes.is_empty() {
            return;
        }
        let combined = notes
            .iter()
            .map(|n| n.note.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let last = notes.into_iter().last();
        let (agent_id, binding) = match last {
            Some(n) => (n.agent_id, n.binding),
            None => (None, None),
        };
        let fut =
            self.dispatch_supplementary_note(thread_id.to_owned(), combined, agent_id, binding);
        tokio::spawn(fut);
    }

    pub async fn active_run_count(&self) -> usize {
        self.active_cancels.lock().await.len()
    }

    pub fn emit(&self, event: PushEvent) {
        self.publisher.emit(event);
    }

    pub(super) fn thread_context_meta(&self, thread_id: &str) -> (String, String, String) {
        if let Ok(thread) = self.store.get_thread(thread_id) {
            let ws_name = self
                .store
                .get_workspace(&thread.workspace_id)
                .map(|w| w.name)
                .unwrap_or_else(|_| thread.workspace_id.clone());
            (thread.workspace_id, ws_name, thread.title)
        } else {
            (
                "unknown".to_owned(),
                "Workspace".to_owned(),
                "Session".to_owned(),
            )
        }
    }

    /// Deliver a mid-run steering instruction (Cmd/Ctrl+Enter, D7):
    /// - If the active Harness protocol supports live hot steering (`claude`, `codex`, `pi`, or demo),
    ///   injects directly over stdio into the running process.
    /// - Otherwise (e.g. ACP CLIs without mid-turn hot steer), honestly reports deferred injection
    ///   and enqueues as the immediate next step when the active turn settles.
    pub async fn steer_run(
        self: &Arc<Self>,
        run_id: &str,
        text: &str,
    ) -> Result<RunSteerResult, RpcError> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "steer text cannot be empty",
            ));
        }

        let live_entry = self.active_steers.lock().await.get(run_id).cloned();
        let mut was_compacting = false;
        if let Some(handle) = live_entry {
            if handle.compacting.load(Ordering::SeqCst) {
                was_compacting = true;
            } else {
                let supports_live = matches!(
                    handle.agent_id.as_str(),
                    "claude" | "codex" | "pi" | "legato-demo"
                );
                if supports_live && handle.tx.send(trimmed.to_owned()).is_ok() {
                    self.publisher.board_steer(run_id, trimmed);
                    // Never enqueue a duplicate if storing the preview fails after delivery.
                    let rid = run_id.to_owned();
                    let input = trimmed.to_owned();
                    if let Ok(Some(thread_id)) = self
                        .store
                        .run_write(move |s| s.record_live_input(&rid, &input))
                        .await
                    {
                        self.emit(PushEvent::ThreadStageSummaryChanged(
                            legato_protocol::ThreadStageSummaryChanged {
                                thread_id,
                                run_id: run_id.to_owned(),
                            },
                        ));
                    }
                    return Ok(RunSteerResult {
                        run_id: run_id.to_owned(),
                        delivered_live: true,
                        mode_label: "已实时注入运行中进程".to_owned(),
                        outcome: SteerOutcome::InjectedLive,
                    });
                }
            }
        }

        // Fallback: enqueue honestly on the thread's silent queue for immediate execution after the active turn.
        let rid = run_id.to_owned();
        let run = self
            .store
            .run_read(move |s| s.get_run(&rid))
            .await
            .map_err(RpcError::from)?;
        let tid = run.thread_id.clone();
        let prompt_q = trimmed.to_owned();
        let _ = self
            .store
            .run_write(move |s| {
                s.enqueue_composer_message(&tid, &prompt_q, Some(&prompt_q), &[], &[], false, None)
            })
            .await;
        let tid_list = run.thread_id.clone();
        if let Ok(items) = self
            .store
            .run_read(move |s| s.list_queued_thread_messages(&tid_list))
            .await
        {
            self.emit(PushEvent::ThreadQueueUpdated(ThreadQueueEvent {
                thread_id: run.thread_id.clone(),
                items,
            }));
        }
        // If run already finished, drain immediately and classify as `RunFinished`!
        let already_finished = !self.active_cancels.lock().await.contains_key(run_id);
        if already_finished {
            self.drain_queued_thread_messages(&run.thread_id).await;
            return Ok(RunSteerResult {
                run_id: run_id.to_owned(),
                delivered_live: false,
                mode_label: "原回合已结束，已作为下一轮立即发出".to_owned(),
                outcome: SteerOutcome::RunFinished,
            });
        }
        if was_compacting {
            return Ok(RunSteerResult {
                run_id: run_id.to_owned(),
                delivered_live: false,
                mode_label: "上下文正在压缩，已排队待压缩后自动注入".to_owned(),
                outcome: SteerOutcome::QueuedBecauseCompacting,
            });
        }
        Ok(RunSteerResult {
            run_id: run_id.to_owned(),
            delivered_live: false,
            mode_label: "将在当前步骤完成后自动注入".to_owned(),
            outcome: SteerOutcome::QueuedNextTurn,
        })
    }

    fn dispatch_queued_thread_message(
        self: &Arc<Self>,
        thread_id: String,
        next_msg: legato_protocol::QueuedThreadMessage,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let engine = Arc::clone(self);
        Box::pin(async move {
            let _ = engine
                .start_run(RunStartParams {
                    thread_id,
                    prompt: next_msg.prompt,
                    title_input: next_msg.user_input,
                    board_enabled: Some(next_msg.board_enabled),
                    drawing: next_msg.drawing,
                    shape: RunShape::Single,
                    agents: next_msg.agents,
                    isolation_mode: IsolationMode::DirectSnapshot,
                    references: next_msg.references,
                    ..Default::default()
                })
                .await;
        })
    }

    /// Drain the oldest silent-queued message (D7) once a thread becomes idle.
    pub(super) async fn drain_queued_thread_messages(self: &Arc<Self>, thread_id: &str) {
        let tid = thread_id.to_owned();
        let popped = self
            .store
            .run_write(move |s| s.pop_next_queued_thread_message(&tid))
            .await
            .ok()
            .flatten();
        let Some(next_msg) = popped else {
            return;
        };
        let tid_list = thread_id.to_owned();
        if let Ok(remaining) = self
            .store
            .run_read(move |s| s.list_queued_thread_messages(&tid_list))
            .await
        {
            self.emit(PushEvent::ThreadQueueUpdated(ThreadQueueEvent {
                thread_id: thread_id.to_owned(),
                items: remaining,
            }));
        }
        let fut = self.dispatch_queued_thread_message(thread_id.to_owned(), next_msg);
        tokio::spawn(fut);
    }

    /// Cancel an active run if it is still running. Uses atomic CAS so terminal states
    /// (`Succeeded | Failed | Cancelled`) are never overwritten, fences in-flight node attempts
    /// by advancing `attempt_epoch`, and releases `threads.active_run_id` via conditional CAS.
    pub async fn cancel_run(&self, run_id: &str) -> Result<RunStatus, RpcError> {
        let cancel_tx = self.active_cancels.lock().await.get(run_id).cloned();
        if let Some(tx) = cancel_tx {
            let _admission = self.admission().await?;
            let rid = run_id.to_owned();
            let outcome = self
                .store
                .run_write(move |s| {
                    let cas = s.transition_run_status_cas(
                        &rid,
                        &[
                            RunStatus::Queued,
                            RunStatus::Running,
                            RunStatus::WaitingApproval,
                        ],
                        RunStatus::Cancelled,
                        None,
                        None,
                        None,
                    )?;
                    match cas {
                        legato_db::CasOutcome::Applied(updated) => {
                            let cancelled_nodes = s.cancel_non_terminal_nodes_for_run(&rid)?;
                            let cleared_thread = s
                                .clear_thread_active_run_if(&updated.thread_id, &rid)?
                                .into_applied();
                            Ok((updated, cancelled_nodes, cleared_thread, true))
                        }
                        legato_db::CasOutcome::Stale { .. } => {
                            let latest = s.get_run(&rid)?;
                            Ok((latest, Vec::new(), None, false))
                        }
                    }
                })
                .await
                .map_err(RpcError::from)?;
            let (updated, cancelled_nodes, cleared_thread, applied) = outcome;
            if applied {
                let _ = tx.send(true);
                self.emit(PushEvent::RunUpdated(updated.clone()));
                for n in cancelled_nodes {
                    self.emit(PushEvent::RunNodeUpdated(n));
                }
                if let Some(thr) = cleared_thread {
                    self.emit(PushEvent::ThreadUpdated(thr));
                }
            }
            return Ok(updated.status);
        }
        let rid = run_id.to_owned();
        let existing = self
            .store
            .run_read(move |s| s.get_run(&rid))
            .await
            .map_err(RpcError::from)?;
        Ok(existing.status)
    }

    /// Start a polymorphic Run (`single | discuss | compare | dag`) and stream real-time push events.
    pub async fn start_run(
        self: &Arc<Self>,
        params: RunStartParams,
    ) -> Result<RunStartResult, RpcError> {
        self.start_with_first_message(params)
            .await
            .map(|(result, _)| result)
    }

    /// The flag comes from the committed message insert. It is internal to the
    /// daemon and never derived from the number of agents, runs or UI requests.
    pub(crate) async fn start_with_first_message(
        self: &Arc<Self>,
        params: RunStartParams,
    ) -> Result<(RunStartResult, bool), RpcError> {
        self.start_with_first_message_and_seed(params, None).await
    }

    pub(crate) async fn start_with_first_message_and_seed(
        self: &Arc<Self>,
        params: RunStartParams,
        seed_diff_bytes: Option<Vec<u8>>,
    ) -> Result<(RunStartResult, bool), RpcError> {
        let _admission = self.admission().await?;
        let tid_lookup = params.thread_id.clone();
        let (thread, workspace) = self
            .store
            .run_read(move |s| {
                let thread = s.get_thread(&tid_lookup)?;
                let workspace = s.get_workspace(&thread.workspace_id)?;
                Ok((thread, workspace))
            })
            .await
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
            let evaluator = crate::infra::PolicyEvaluator::new(self.store.clone());
            let validation = crate::infra::validate_workflow_with_policy(
                &def,
                &evaluator,
                Some(&workspace.id),
                Some(&cwd),
            );
            if !validation.valid {
                let first_code = validation
                    .issues
                    .iter()
                    .find(|i| i.severity == legato_protocol::WorkflowIssueSeverity::Error)
                    .or_else(|| validation.issues.first())
                    .map_or(ErrorCode::WorkflowInvalid, |i| i.code);
                let detail = validation
                    .issues
                    .iter()
                    .filter(|i| i.severity == legato_protocol::WorkflowIssueSeverity::Error)
                    .map(|i| i.detail.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(RpcError::new(first_code, detail));
            }
            Some((def, validation.topological_order))
        } else {
            None
        };

        let selections = resolve_agent_selections(
            &self.agents,
            &params.agents,
            &params.prompt,
            params.isolation_mode,
        );

        let thread_id_for_db = thread.id.clone();
        let prompt_for_db = params.prompt.clone();
        let shape_for_db = params.shape;
        let isolation_for_db = params.isolation_mode;
        let workflow_def_id_for_db = params.workflow_def_id.clone();
        let mut params = params;
        params.agents = selections;
        let user_input = params.title_input.take();
        let resolved = params.clone();
        let mut dag_def = parsed_dag.as_ref().map(|(def, _)| def.clone());
        let snapshot = if let Some(def) = &mut dag_def {
            let fp = def.compute_fingerprint();
            def.frozen_fingerprint = Some(fp.clone());
            Some((def.to_yaml()?, fp))
        } else {
            None
        };
        let (user_msg, first_user, run, updated_thread, nodes) = self
            .store
            .run_write(move |s| {
                // Heal stale active_run_id only if the referenced run is already terminal/missing.
                if let Ok(cur_thr) = s.get_thread(&thread_id_for_db)
                    && let Some(existing_rid) = cur_thr.active_run_id.as_deref()
                {
                    let is_inactive = match s.get_run(existing_rid) {
                        Ok(r) => r.status.is_terminal(),
                        Err(_) => true,
                    };
                    if is_inactive {
                        let _ = s.clear_thread_active_run_if(&thread_id_for_db, existing_rid);
                    }
                }
                let primary_agent = resolved.agents.first().map(|sel| sel.agent_id.as_str());
                let run = s.create_run(
                    &thread_id_for_db,
                    shape_for_db,
                    isolation_for_db,
                    &prompt_for_db,
                    primary_agent,
                    workflow_def_id_for_db.as_deref(),
                )?;
                let updated_thread = match s.claim_thread_active_run(&thread_id_for_db, &run.id)? {
                    legato_db::CasOutcome::Applied(t) => t,
                    legato_db::CasOutcome::Stale { current_status, .. } => {
                        let _ = s.transition_run_status_cas(
                            &run.id,
                            &[RunStatus::Queued],
                            RunStatus::Cancelled,
                            None,
                            Some("CONFLICT"),
                            Some("thread already has an active run"),
                        );
                        return Err(legato_db::DbError::Conflict(format!(
                            "thread {thread_id_for_db} already has active run {current_status}"
                        )));
                    }
                };
                s.save_run_context(&run.id, &resolved)?;
                if let Some((yaml, fingerprint)) = snapshot {
                    s.save_workflow_frozen_def(&run.id, &yaml, &fingerprint)?;
                }
                let (user_msg, first_user) = s.append_run_prompt(
                    &thread_id_for_db,
                    &run.id,
                    &prompt_for_db,
                    user_input.as_deref(),
                )?;
                let nodes = materialize_nodes(
                    s,
                    &run,
                    &prompt_for_db,
                    &resolved.agents,
                    parsed_dag.as_ref(),
                )?;
                Ok((user_msg, first_user, run, updated_thread, nodes))
            })
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::MessageCreated(user_msg));
        let result = RunStartResult { run, nodes };
        self.launch_execution(
            &result,
            updated_thread,
            workspace,
            params,
            dag_def,
            seed_diff_bytes,
            false,
        )
        .await;
        Ok((result, first_user))
    }

    /// Fresh starts and recovery use the same resolved native selections, billing and guardrails.
    #[allow(clippy::too_many_arguments)]
    async fn launch_execution(
        self: &Arc<Self>,
        result: &RunStartResult,
        updated_thread: legato_protocol::Thread,
        workspace: legato_protocol::Workspace,
        params: RunStartParams,
        dag_def: Option<WorkflowDef>,
        seed_diff_bytes: Option<Vec<u8>>,
        resuming: bool,
    ) {
        let run = &result.run;
        let nodes = &result.nodes;
        let selections = &params.agents;
        let cwd = PathBuf::from(&workspace.root_path);
        let (cancel_tx, cancel_rx) = watch::channel(false);
        self.active_cancels
            .lock()
            .await
            .insert(run.id.clone(), cancel_tx);

        if params.board_enabled == Some(true)
            && run.shape == RunShape::Single
            && run.primary_agent_id.as_deref() == Some("codex")
        {
            self.publisher.board_start(&run.id);
        }
        self.emit(PushEvent::ThreadUpdated(updated_thread));
        self.emit(PushEvent::RunUpdated(run.clone()));
        for node in nodes {
            self.emit(PushEvent::RunNodeUpdated(node.clone()));
        }

        let explicit_legacy_permission = params.permission_mode.is_some();
        let eff_perm = if run.isolation_mode == IsolationMode::ReadOnly {
            PermissionMode::ReadOnly
        } else {
            params.permission_mode.unwrap_or(PermissionMode::Ask)
        };
        self.run_permissions
            .lock()
            .await
            .insert(run.id.clone(), eff_perm);

        let engine = Arc::clone(self);
        let run_clone = run.clone();
        let nodes_clone = nodes.clone();
        let workspace_label = workspace.name.clone();
        let workspace_id = workspace.id;
        let references = params.references;
        let excluded_memory_ids = params.excluded_memory_ids;
        let reasoning_map: HashMap<String, Option<String>> = selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.reasoning_effort.clone()))
            .collect();
        let binding_map: HashMap<String, Option<AgentBinding>> = selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.binding_override.clone()))
            .collect();
        let native_permission_map: HashMap<String, Option<NativePermissionSelection>> = selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.native_permission.clone()))
            .collect();
        let smart_risk_assist_map: HashMap<String, Option<bool>> = selections
            .iter()
            .map(|s| (s.agent_id.clone(), s.smart_risk_assist))
            .collect();

        if let Some(ref def) = dag_def {
            self.dag_defs
                .lock()
                .await
                .insert(run.id.clone(), def.clone());
        }

        let ctx = RunExecutionContext {
            resuming,
            cwd,
            workspace_label,
            workspace_id,
            references,
            excluded_memory_ids,
            reasoning_map,
            binding_map,
            native_permission_map,
            smart_risk_assist_map,
            default_native_permission: params.native_permission,
            default_smart_risk_assist: params.smart_risk_assist,
            explicit_legacy_permission,
            auto_verify: params.auto_verify.unwrap_or(true),
            verify_command: params.verify_command,
            dag_def,
            cancel_rx,
            seed_diff_bytes,
        };
        tokio::spawn(async move {
            engine.execute_run_task(run_clone, nodes_clone, ctx).await;
        });
    }

    /// Execute a 1-click mid-write failover continuation from a previously failed run onto
    /// `params.target_slot`, preserving workspace diff (including isolated `WorktreeCow` edits!)
    /// and context via Live Context Spine.
    pub async fn handoff_continue(
        self: &Arc<Self>,
        params: RunHandoffContinueParams,
    ) -> Result<RunStartResult, RpcError> {
        let rid = params.run_id.clone();
        let (prev_run, seed_diff_bytes) = self
            .store
            .run_read(move |s| {
                let run = s.get_run(&rid)?;
                let seed = if run.isolation_mode == IsolationMode::WorktreeCow {
                    s.list_patches_for_run(&run.id)
                        .ok()
                        .and_then(|mut patches| patches.pop())
                        .and_then(|p| s.get_blob(&p.diff_blob_hash).ok())
                        .filter(|b| !b.is_empty())
                } else {
                    None
                };
                Ok((run, seed))
            })
            .await
            .map_err(RpcError::from)?;
        let continuation_prompt = format!(
            "Continue the previous task that was interrupted due to quota/rate limits. \
             Inspect any existing modifications in the current workspace diff and finish cleanly without duplicating completed work:\n\n{}",
            prev_run.prompt
        );
        self.start_with_first_message_and_seed(
            RunStartParams {
                board_enabled: None,
                drawing: None,
                title_input: None,
                thread_id: prev_run.thread_id,
                prompt: continuation_prompt,
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: params.target_slot.agent_id,
                    model: params.target_slot.model,
                    reasoning_effort: None,
                    role_tag: Some("Failover Continuation".to_owned()),
                    binding_override: Some(params.target_slot.binding),
                    native_permission: params.target_slot.native_permission,
                    smart_risk_assist: params.target_slot.smart_risk_assist,
                }],
                isolation_mode: prev_run.isolation_mode,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            },
            seed_diff_bytes,
        )
        .await
        .map(|(res, _)| res)
    }
}

fn materialize_nodes(
    store: &Store,
    run: &Run,
    prompt: &str,
    selections: &[AgentSelection],
    parsed_dag: Option<&(WorkflowDef, Vec<String>)>,
) -> legato_db::DbResult<Vec<RunNode>> {
    let mut nodes = Vec::new();
    match run.shape {
        RunShape::Single => {
            let sel = &selections[0];
            let node = store.create_run_node(
                &run.id,
                "answer",
                NodeKind::Agent,
                &format!("Agent · {}", sel.agent_id),
                Some(&sel.agent_id),
                sel.model.as_deref(),
                &[],
                Some(prompt),
            )?;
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
                let node = store.create_run_node(
                    &run.id,
                    &key,
                    NodeKind::Agent,
                    &format!("Candidate {} · {}{role_suffix}", idx + 1, sel.agent_id),
                    Some(&sel.agent_id),
                    sel.model.as_deref(),
                    &[],
                    Some(prompt),
                )?;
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
                let node = store.create_run_node(
                    &run.id,
                    &key,
                    NodeKind::Agent,
                    &format!("Perspective {} · {}{role_suffix}", idx + 1, sel.agent_id),
                    Some(&sel.agent_id),
                    sel.model.as_deref(),
                    &[],
                    Some(prompt),
                )?;
                nodes.push(node);
            }
            let chair = &selections[0];
            let synth = store.create_run_node(
                &run.id,
                "synthesis",
                NodeKind::Agent,
                &format!("Synthesis · {}", chair.agent_id),
                Some(&chair.agent_id),
                chair.model.as_deref(),
                &perspective_keys,
                Some(prompt),
            )?;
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
                            NodeKind::Agent | NodeKind::Discuss | NodeKind::Compare => {
                                wf_node.prompt.as_deref()
                            }
                            NodeKind::Command => wf_node.command.as_deref(),
                            NodeKind::Gate => wf_node.gate_prompt.as_deref(),
                        };
                        let node = store.create_run_node(
                            &run.id,
                            &wf_node.id,
                            wf_node.kind,
                            &label,
                            wf_node.agent.as_deref(),
                            wf_node.model.as_deref(),
                            &wf_node.deps,
                            input_text,
                        )?;
                        nodes.push(node);
                    }
                }
            }
        }
    }
    Ok(nodes)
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
            native_permission: decision.slot.native_permission,
            smart_risk_assist: decision.slot.smart_risk_assist,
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
                    native_permission: sel
                        .native_permission
                        .clone()
                        .or(decision.slot.native_permission),
                    smart_risk_assist: sel.smart_risk_assist.or(decision.slot.smart_risk_assist),
                }
            } else {
                sel.clone()
            }
        })
        .collect()
}
