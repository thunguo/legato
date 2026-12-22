use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use legato_db::{BeginResolveOutcome, CreateAskOutcome, NewAttentionItem, Store};
use legato_protocol::{
    AttentionAskMode, AttentionAskParams, AttentionAskResult, AttentionAskStatus,
    AttentionDecision, AttentionDecisionAction, AttentionItem, AttentionKind, AttentionListParams,
    AttentionListResult, AttentionMarkReadResult, AttentionMarkSeenResult, AttentionMessage,
    AttentionResolveParams, AttentionResolveResult, AttentionStatus, AttentionSummary,
    AttentionSummaryState, ErrorCode, NodeStatus, NoteDeliveryMode, PushEvent, RpcError, RunStatus,
};
use tokio::sync::{Mutex, oneshot};

use crate::infra::EventPublisher;

/// Minimum window after a blocking item is raised during which transient status heartbeats
/// must NOT mask the thread's blocking state (`2s BLOCKED_GUARD`).
pub const BLOCKED_GUARD_WINDOW: Duration = Duration::from_secs(2);

/// Boxed async delivery callback invoked when a blocking item has no in-memory live process waiter
/// (for example: `FailoverOffer`, `CandidatePick`, or a `HumanGate` re-attached after daemon restart).
pub type ExternalDeliveryFn = Box<
    dyn Fn(
            AttentionItem,
            AttentionDecision,
        ) -> Pin<Box<dyn Future<Output = Result<NoteDeliveryMode, String>> + Send>>
        + Send
        + Sync,
>;

/// Two-phase delivery envelope sent from `AttentionBus::resolve` to a live suspended producer
/// (Harness protocol bridge, DAG gate node, or MCP tool/elicitation handler).
#[derive(Debug)]
pub struct AttentionDeliveryEnvelope {
    pub decision: AttentionDecision,
    pub ack_tx: oneshot::Sender<Result<NoteDeliveryMode, String>>,
}

#[derive(Debug)]
struct AttentionWaiter {
    supports_inline_note: bool,
    tx: oneshot::Sender<AttentionDeliveryEnvelope>,
}

/// Application-level, global, reliable bidirectional Attention Bus.
///
/// Every blocking request (7 Harnesses, Workflow Gates, Compare Candidate Pick, Failover Offer,
/// and reserved MCP Hub approvals/elicitations/sampling) and every non-blocking activity item
/// (`run_completed`, `run_failed`, `handoff_done`) flows exclusively through `AttentionBus::raise`.
pub struct AttentionBus {
    store: Store,
    publisher: EventPublisher,
    waiters: Mutex<HashMap<String, AttentionWaiter>>,
    /// Per-item `WAITING_USER_ANSWER` delivery lock serializing concurrent resolves on the same item.
    resolve_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Per-thread `2s BLOCKED_GUARD` timestamps preventing late heartbeats from clobbering blocking state.
    blocked_guard_until: Mutex<HashMap<String, Instant>>,
}

impl std::fmt::Debug for AttentionBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttentionBus")
            .field("latest_seq", &self.publisher.latest_seq())
            .finish_non_exhaustive()
    }
}

impl AttentionBus {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher) -> Self {
        Self {
            store,
            publisher,
            waiters: Mutex::new(HashMap::new()),
            resolve_locks: Mutex::new(HashMap::new()),
            blocked_guard_until: Mutex::new(HashMap::new()),
        }
    }

    async fn acquire_item_resolve_lock(&self, item_id: &str) -> Arc<Mutex<()>> {
        let mut map = self.resolve_locks.lock().await;
        Arc::clone(
            map.entry(item_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Record the 2-second `BLOCKED_GUARD` window for `thread_id` whenever a blocking request arrives.
    pub async fn record_blocked_guard(&self, thread_id: &str) {
        self.blocked_guard_until
            .lock()
            .await
            .insert(thread_id.to_owned(), Instant::now() + BLOCKED_GUARD_WINDOW);
    }

    /// Returns `true` if `thread_id` raised a blocking attention item within the last 2 seconds.
    pub async fn is_blocked_guarded(&self, thread_id: &str) -> bool {
        let mut map = self.blocked_guard_until.lock().await;
        match map.get(thread_id).copied() {
            Some(until) if Instant::now() < until => true,
            Some(_) => {
                map.remove(thread_id);
                false
            }
            None => false,
        }
    }

    #[must_use]
    pub fn publisher(&self) -> &EventPublisher {
        &self.publisher
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Single authoritative producer entrypoint: persist to `attention_items` first,
    /// then emit a sequenced durable `AttentionChanged` push event.
    pub fn raise(&self, input: NewAttentionItem) -> Result<AttentionItem, RpcError> {
        let item = self
            .store
            .create_attention_item(input)
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::AttentionChanged(item.clone()));
        Ok(item)
    }

    /// Raise a blocking item and atomically attach a live two-phase delivery waiter
    /// BEFORE publishing `AttentionChanged`, eliminating race windows.
    pub async fn raise_blocking_with_waiter(
        &self,
        input: NewAttentionItem,
        supports_inline_note: bool,
    ) -> Result<(AttentionItem, oneshot::Receiver<AttentionDeliveryEnvelope>), RpcError> {
        let item = self
            .store
            .run_write(move |s| s.create_attention_item(input))
            .await
            .map_err(RpcError::from)?;
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().await.insert(
            item.id.clone(),
            AttentionWaiter {
                supports_inline_note,
                tx,
            },
        );
        self.record_blocked_guard(&item.thread_id).await;
        self.publisher
            .emit(PushEvent::AttentionChanged(item.clone()));
        Ok((item, rx))
    }

    /// Drop any live waiter and transition a still-open blocking item to `expired`.
    pub async fn expire_item(
        &self,
        item_id: &str,
        reason: &str,
    ) -> Result<AttentionItem, RpcError> {
        self.waiters.lock().await.remove(item_id);
        let iid = item_id.to_owned();
        let why = reason.to_owned();
        let updated = self
            .store
            .run_write(move |s| s.expire_attention_item(&iid, &why))
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::AttentionChanged(updated.clone()));
        Ok(updated)
    }

    /// Reconcile non-terminal blocking items and pending outbox rows on daemon startup / hot upgrade.
    ///
    /// - `human_gate`: preserved as `pending` if the DAG node is still `waiting_approval`
    ///   (re-attachable via `RunEngine::resume_reattached_dag_gate`), otherwise expired cleanly.
    /// - `candidate_pick` / `failover_offer`: DB-driven, preserved cleanly across restarts.
    /// - Live subprocess items (`permission`, `question`, `mcp_*`): child process is gone after
    ///   restart, so expired cleanly with an explicit reason (never leaving zombie pending items).
    pub fn reconcile_on_startup(&self) -> usize {
        let Ok(open_items) = self.store.list_non_terminal_blocking_attention() else {
            return 0;
        };
        let mut reconciled = 0usize;
        for item in open_items {
            match item.kind {
                AttentionKind::HumanGate => {
                    let still_waiting = item
                        .node_id
                        .as_deref()
                        .and_then(|nid| self.store.get_run_node(nid).ok())
                        .is_some_and(|n| n.status == NodeStatus::WaitingApproval);
                    if !still_waiting
                        && let Ok(exp) = self
                            .store
                            .expire_attention_item(&item.id, "审批节点已不在等待状态")
                    {
                        self.publisher.emit(PushEvent::AttentionChanged(exp));
                        reconciled += 1;
                    }
                }
                AttentionKind::CandidatePick | AttentionKind::FailoverOffer => {
                    // Pure DB/RPC-driven items survive restarts cleanly.
                }
                AttentionKind::Permission
                | AttentionKind::Question
                | AttentionKind::McpToolApproval
                | AttentionKind::McpElicitation
                | AttentionKind::McpSampling => {
                    if let Ok(exp) = self
                        .store
                        .expire_attention_item(&item.id, "执行进程已结束（守护进程已重启）")
                    {
                        self.publisher.emit(PushEvent::AttentionChanged(exp));
                        reconciled += 1;
                    }
                    if let Some(run_id) = &item.run_id
                        && let Ok(run) = self.store.get_run(run_id)
                        && matches!(run.status, RunStatus::Running | RunStatus::WaitingApproval)
                        && let Ok(failed) = self.store.update_run_status(
                            run_id,
                            RunStatus::Failed,
                            None,
                            Some("DAEMON_UPGRADING"),
                            Some("Daemon restarted while harness subprocess was waiting for input"),
                        )
                    {
                        self.publisher.emit(PushEvent::RunUpdated(failed));
                    }
                }
                AttentionKind::RunCompleted
                | AttentionKind::RunFailed
                | AttentionKind::HandoffDone => {}
            }
        }

        // Reconcile any orphaned outbox rows whose target items were expired above.
        if let Ok(pending_outbox) = self.store.list_pending_outbox() {
            for entry in pending_outbox {
                if let Ok(item) = self.store.get_attention_item(&entry.item_id)
                    && item.status == AttentionStatus::Expired
                {
                    let _ = self.store.mark_outbox_failed(
                        &entry.id,
                        &entry.item_id,
                        "target expired after daemon restart",
                    );
                }
            }
        }

        reconciled
    }

    pub fn list(&self, params: &AttentionListParams) -> Result<AttentionListResult, RpcError> {
        let items = self
            .store
            .list_attention_items(params)
            .map_err(RpcError::from)?;
        let actionable_count = self
            .store
            .count_actionable_attention()
            .map_err(RpcError::from)?;
        let unread_activity_count = self.store.count_unread_activity().map_err(RpcError::from)?;
        let latest_seq = self.publisher.latest_seq();
        Ok(AttentionListResult {
            items,
            actionable_count,
            unread_activity_count,
            latest_seq,
        })
    }

    pub fn get(&self, item_id: &str) -> Result<AttentionItem, RpcError> {
        self.store
            .get_attention_item(item_id)
            .map_err(RpcError::from)
    }

    pub fn mark_read(&self, item_ids: &[String]) -> Result<AttentionMarkReadResult, RpcError> {
        let (updated_count, unread_activity_count) = self
            .store
            .mark_attention_read(item_ids)
            .map_err(RpcError::from)?;
        for id in item_ids {
            if let Ok(item) = self.store.get_attention_item(id) {
                self.publisher.emit(PushEvent::AttentionChanged(item));
            }
        }
        Ok(AttentionMarkReadResult {
            updated_count,
            unread_activity_count,
        })
    }

    /// Mark blocking items as seen (`RankSeen` demotion) without changing `updated_at`.
    pub fn mark_seen(&self, item_ids: &[String]) -> Result<AttentionMarkSeenResult, RpcError> {
        let updated_count = self
            .store
            .mark_attention_seen(item_ids)
            .map_err(RpcError::from)?;
        for id in item_ids {
            if let Ok(item) = self.store.get_attention_item(id) {
                self.publisher.emit(PushEvent::AttentionChanged(item));
            }
        }
        Ok(AttentionMarkSeenResult { updated_count })
    }

    /// Resolve a blocking item using explicit typed actions, `client_request_id` idempotency,
    /// `expected_version` optimistic locking, durable outbox staging, and two-phase ACK.
    ///
    /// Note: free-form text NEVER infers approval — `params.action` is always authoritative.
    pub async fn resolve(
        &self,
        params: AttentionResolveParams,
        external_delivery: Option<ExternalDeliveryFn>,
    ) -> Result<AttentionResolveResult, RpcError> {
        if params.client_request_id.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "client_request_id is required for idempotent resolution",
            ));
        }

        // `WAITING_USER_ANSWER` delivery lock: serialize concurrent resolve attempts per item
        // so double-clicks or racing tabs never double-deliver to a paused Harness subprocess.
        let item_lock = self.acquire_item_resolve_lock(&params.item_id).await;
        let _delivery_guard = item_lock.lock().await;

        let has_note = params.note.as_deref().is_some_and(|s| !s.trim().is_empty());
        let initial_note_delivery = if !has_note {
            NoteDeliveryMode::None
        } else {
            let waiters = self.waiters.lock().await;
            match waiters.get(&params.item_id) {
                Some(w) if w.supports_inline_note => NoteDeliveryMode::InlineWithResponse,
                Some(_) => NoteDeliveryMode::QueuedAsNextMessage,
                None => NoteDeliveryMode::InlineWithResponse,
            }
        };

        let begin_params = params.clone();
        match self
            .store
            .run_write(move |s| s.begin_attention_resolve(&begin_params, initial_note_delivery))
            .await
            .map_err(RpcError::from)?
        {
            BeginResolveOutcome::Conflict { latest_item } => Ok(AttentionResolveResult {
                item: latest_item,
                conflict: true,
                idempotent_replay: false,
                auto_resolved_ids: Vec::new(),
            }),
            BeginResolveOutcome::IdempotentReplay { item, .. } => Ok(AttentionResolveResult {
                item,
                conflict: false,
                idempotent_replay: true,
                auto_resolved_ids: Vec::new(),
            }),
            BeginResolveOutcome::Accepted {
                item: awaiting_item,
                outbox_id,
                decision,
            } => {
                // Publish intermediate `awaiting_delivery` state immediately so UI reflects saved decision.
                self.publisher
                    .emit(PushEvent::AttentionChanged(awaiting_item.clone()));

                let delivery_result = self
                    .deliver_to_target(&awaiting_item, decision.clone(), external_delivery.as_ref())
                    .await;

                let final_item = match delivery_result {
                    Ok(actual_note_mode) => {
                        let aid = awaiting_item.id.clone();
                        let oid = outbox_id.clone();
                        let update_note = has_note && actual_note_mode != initial_note_delivery;
                        let resolved = self
                            .store
                            .run_write(move |s| {
                                if update_note {
                                    let _ = s.update_decision_note_delivery(&aid, actual_note_mode);
                                }
                                s.mark_outbox_delivered(&oid, &aid)
                            })
                            .await
                            .map_err(RpcError::from)?;
                        self.publisher
                            .emit(PushEvent::AttentionChanged(resolved.clone()));
                        resolved
                    }
                    Err(err_msg) => {
                        let aid = awaiting_item.id.clone();
                        let oid = outbox_id.clone();
                        let failed = self
                            .store
                            .run_write(move |s| s.mark_outbox_failed(&oid, &aid, &err_msg))
                            .await
                            .map_err(RpcError::from)?;
                        self.publisher
                            .emit(PushEvent::AttentionChanged(failed.clone()));
                        failed
                    }
                };

                // Optional `allow_similar`: resolve ONLY strictly matching sibling pending items
                // (never `HumanGate`, and for `Permission`/`McpToolApproval` matched by server/tool/command verb+cwd).
                let mut auto_resolved_ids = Vec::new();
                if params.action == AttentionDecisionAction::AllowSimilar
                    && params.command_override.is_none()
                    && final_item.status == AttentionStatus::Resolved
                    && final_item.kind != AttentionKind::HumanGate
                {
                    let tid = final_item.thread_id.clone();
                    let kind = final_item.kind;
                    let fid = final_item.id.clone();
                    let anchor = final_item.clone();
                    let peers = self
                        .store
                        .run_read(move |s| {
                            let mut peers = s.list_pending_similar_attention(&tid, kind, &fid)?;
                            peers.retain(|peer| same_allow_similar_scope(s, &anchor, peer));
                            Ok(peers)
                        })
                        .await
                        .unwrap_or_default();
                    for peer in peers {
                        let peer_params = AttentionResolveParams {
                            item_id: peer.id.clone(),
                            expected_version: peer.version,
                            client_request_id: format!(
                                "{}:similar:{}",
                                params.client_request_id, peer.id
                            ),
                            action: AttentionDecisionAction::Allow,
                            selected_option_ids: Vec::new(),
                            answer_text: None,
                            note: None,
                            chosen_node_id: None,
                            decided_by: params.decided_by.clone(),
                            command_override: None,
                            exit_plan_action: None,
                        };
                        if let Ok(BeginResolveOutcome::Accepted {
                            item: peer_awaiting,
                            outbox_id: peer_outbox,
                            decision: peer_dec,
                        }) = self
                            .store
                            .run_write(move |s| {
                                s.begin_attention_resolve(&peer_params, NoteDeliveryMode::None)
                            })
                            .await
                        {
                            self.publisher
                                .emit(PushEvent::AttentionChanged(peer_awaiting.clone()));
                            match self
                                .deliver_to_target(
                                    &peer_awaiting,
                                    peer_dec,
                                    external_delivery.as_ref(),
                                )
                                .await
                            {
                                Ok(_) => {
                                    let poid = peer_outbox.clone();
                                    let paid = peer_awaiting.id.clone();
                                    if let Ok(peer_resolved) = self
                                        .store
                                        .run_write(move |s| s.mark_outbox_delivered(&poid, &paid))
                                        .await
                                    {
                                        self.publisher
                                            .emit(PushEvent::AttentionChanged(peer_resolved));
                                        auto_resolved_ids.push(peer.id);
                                    }
                                }
                                Err(err_msg) => {
                                    let poid = peer_outbox.clone();
                                    let paid = peer_awaiting.id.clone();
                                    if let Ok(peer_failed) = self
                                        .store
                                        .run_write(move |s| {
                                            s.mark_outbox_failed(&poid, &paid, &err_msg)
                                        })
                                        .await
                                    {
                                        self.publisher
                                            .emit(PushEvent::AttentionChanged(peer_failed));
                                    }
                                }
                            }
                        }
                    }
                }

                Ok(AttentionResolveResult {
                    item: final_item,
                    conflict: false,
                    idempotent_replay: false,
                    auto_resolved_ids,
                })
            }
        }
    }

    /// Retry delivery for a single persisted `attention_outbox` record (used by L4 retry worker).
    pub async fn retry_outbox_delivery(
        &self,
        outbox_id: &str,
        item: &AttentionItem,
        decision: AttentionDecision,
        external_delivery: Option<&ExternalDeliveryFn>,
    ) -> Result<bool, RpcError> {
        match self
            .deliver_to_target(item, decision, external_delivery)
            .await
        {
            Ok(_) => {
                let oid = outbox_id.to_owned();
                let aid = item.id.clone();
                let resolved = self
                    .store
                    .run_write(move |s| s.mark_outbox_delivered(&oid, &aid))
                    .await
                    .map_err(RpcError::from)?;
                self.publisher.emit(PushEvent::AttentionChanged(resolved));
                Ok(true)
            }
            Err(err_msg) => {
                let oid = outbox_id.to_owned();
                let aid = item.id.clone();
                if let Ok(failed) = self
                    .store
                    .run_write(move |s| s.mark_outbox_failed(&oid, &aid, &err_msg))
                    .await
                {
                    self.publisher.emit(PushEvent::AttentionChanged(failed));
                }
                Ok(false)
            }
        }
    }

    async fn deliver_to_target(
        &self,
        item: &AttentionItem,
        decision: AttentionDecision,
        external_delivery: Option<&ExternalDeliveryFn>,
    ) -> Result<NoteDeliveryMode, String> {
        let waiter = self.waiters.lock().await.remove(&item.id);
        if let Some(w) = waiter {
            let has_note = decision
                .note
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            let (ack_tx, ack_rx) = oneshot::channel();
            if w.tx
                .send(AttentionDeliveryEnvelope { decision, ack_tx })
                .is_err()
            {
                return Err("target producer channel closed before delivery".to_owned());
            }
            match tokio::time::timeout(Duration::from_secs(10), ack_rx).await {
                Ok(Ok(Ok(mode))) => Ok(mode),
                Ok(Ok(Err(e))) => Err(e),
                Ok(Err(_)) => {
                    // Producer dropped ack_tx after consuming decision cleanly; infer note mode.
                    Ok(if !has_note {
                        NoteDeliveryMode::None
                    } else if w.supports_inline_note {
                        NoteDeliveryMode::InlineWithResponse
                    } else {
                        NoteDeliveryMode::QueuedAsNextMessage
                    })
                }
                Err(_) => Err("timed out awaiting target delivery acknowledgement".to_owned()),
            }
        } else if let Some(ext) = external_delivery {
            ext(item.clone(), decision).await
        } else {
            Err("no active target waiter or fallback resolver registered".to_owned())
        }
    }

    /// Record a follow-up ask question (idempotent + optimistic version checked) and emit push events.
    pub fn record_ask(
        &self,
        params: &AttentionAskParams,
        responder_agent_id: Option<&str>,
        responder_slot_key: Option<&str>,
        mode: AttentionAskMode,
    ) -> Result<(AttentionAskResult, bool), RpcError> {
        if params.client_request_id.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "client_request_id is required for idempotent ask",
            ));
        }
        if params.question.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "follow-up question cannot be empty",
            ));
        }

        match self
            .store
            .create_attention_ask(params, responder_agent_id, responder_slot_key, mode)
            .map_err(RpcError::from)?
        {
            CreateAskOutcome::Conflict { latest_item } => Ok((
                AttentionAskResult {
                    item: latest_item,
                    message: None,
                    conflict: true,
                    idempotent_replay: false,
                },
                false,
            )),
            CreateAskOutcome::IdempotentReplay { item, message } => Ok((
                AttentionAskResult {
                    item,
                    message: Some(message),
                    conflict: false,
                    idempotent_replay: true,
                },
                false,
            )),
            CreateAskOutcome::Created { item, message } => {
                self.publisher
                    .emit(PushEvent::AttentionMessageAdded(message.clone()));
                self.publisher
                    .emit(PushEvent::AttentionChanged(item.clone()));
                Ok((
                    AttentionAskResult {
                        item,
                        message: Some(message),
                        conflict: false,
                        idempotent_replay: false,
                    },
                    true,
                ))
            }
        }
    }

    /// Finalize a follow-up ask Q&A exchange and emit both `AttentionMessageAdded` and `AttentionChanged`.
    pub fn finish_ask(
        &self,
        message_id: &str,
        status: AttentionAskStatus,
        answer_md: Option<&str>,
        bypass_run_id: Option<&str>,
    ) -> Result<(AttentionItem, AttentionMessage), RpcError> {
        let (item, msg) = self
            .store
            .complete_attention_ask(message_id, status, answer_md, bypass_run_id)
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::AttentionMessageAdded(msg.clone()));
        self.publisher
            .emit(PushEvent::AttentionChanged(item.clone()));
        Ok((item, msg))
    }

    /// Update the model-generated completion summary state & payload on an activity item.
    pub fn update_summary(
        &self,
        item_id: &str,
        state: AttentionSummaryState,
        summary: Option<&AttentionSummary>,
        error: Option<&str>,
    ) -> Result<AttentionItem, RpcError> {
        let updated = self
            .store
            .update_attention_summary(item_id, state, summary, error)
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::AttentionChanged(updated.clone()));
        Ok(updated)
    }
}

/// Each sibling has its own arguments and active run rules. The initial approval
/// only replaces the ordinary interaction prompt, never a policy-mandated Ask.
fn same_allow_similar_scope(
    store: &Store,
    anchor: &AttentionItem,
    candidate: &AttentionItem,
) -> bool {
    use crate::infra::policy::{PolicyEvalContext, PolicyEvaluator};
    use legato_protocol::{ActionSurface, PolicyEffect};
    use std::path::Path;
    if anchor.kind != candidate.kind
        || anchor.workspace_id != candidate.workspace_id
        || anchor.thread_id != candidate.thread_id
    {
        return false;
    }
    let (Ok(a), Ok(b)) = (
        serde_json::from_str::<serde_json::Value>(&anchor.evidence_json),
        serde_json::from_str::<serde_json::Value>(&candidate.evidence_json),
    ) else {
        return false;
    };
    let evaluator = PolicyEvaluator::new(store.clone());
    let mut ctx = PolicyEvalContext {
        workspace_id: Some(&candidate.workspace_id),
        thread_id: Some(&candidate.thread_id),
        run_id: candidate.run_id.as_deref(),
        ..Default::default()
    };
    match candidate.kind {
        AttentionKind::Permission => {
            let Some(signature) = permission_similarity_signature(&b) else {
                return false;
            };
            if permission_similarity_signature(&a).as_ref() != Some(&signature)
                || anchor.agent_id != candidate.agent_id
                || candidate.agent_id.as_deref() != Some(signature.0)
            {
                return false;
            }
            let cwd = Path::new(signature.3);
            ctx.workspace_root = Some(cwd);
            let Some(command) = b["command"].as_str() else {
                return false;
            };
            let decision =
                evaluator.evaluate_command_for_harness(command, Some(cwd), &ctx, signature.0);
            decision.effect == PolicyEffect::Allow
                || (decision.effect == PolicyEffect::Ask && decision.origin.is_none())
        }
        AttentionKind::McpToolApproval => {
            let (Some(server), Some(tool), Some(name), Some(args)) = (
                b["server_id"].as_str(),
                b["raw_tool"].as_str(),
                b["tool_name"].as_str(),
                b.get("arguments"),
            ) else {
                return false;
            };
            if server.is_empty()
                || tool.is_empty()
                || !args.is_object()
                || a["server_id"] != server
                || a["raw_tool"] != tool
            {
                return false;
            }
            let Some((slug, raw)) = name.split_once("__") else {
                return false;
            };
            if raw != tool {
                return false;
            }
            let Ok(Some(schema)) = store.get_mcp_tool_schema(server, tool) else {
                return false;
            };
            if schema.input_schema_json.is_empty() || a["action_surface"] != b["action_surface"] {
                return false;
            }
            // Only ordinary agent calls may share an Inbox decision. Cron and
            // direct desktop calls have independent surface policies.
            if !matches!(
                serde_json::from_value::<ActionSurface>(b["action_surface"].clone()),
                Ok(ActionSurface::AgentMcp)
            ) {
                return false;
            }
            ctx.tool_risk_class = schema.risk_class;
            ctx.schema_quarantined = schema.quarantined;
            ctx.action_surface = ActionSurface::AgentMcp;
            evaluator
                .evaluate_mcp_tool(server, slug, tool, args, &ctx)
                .effect
                == PolicyEffect::Allow
        }
        _ => false,
    }
}

fn permission_similarity_signature(ev: &serde_json::Value) -> Option<(&str, &str, String, &str)> {
    if ev["has_patch_paths"] == true {
        return None;
    }
    let harness = ev["harness"].as_str().filter(|h| !h.is_empty())?;
    let tool = ev
        .get("tool_name")
        .or_else(|| ev.get("method"))
        .or_else(|| ev.pointer("/toolCall/name"))
        .or_else(|| ev.pointer("/toolCall/kind"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())?;
    let verb = crate::infra::policy::session_command_verb(ev["command"].as_str()?)?;
    let cwd = ev["cwd"].as_str().filter(|s| !s.is_empty())?;
    Some((harness, tool, verb, cwd))
}

#[cfg(test)]
mod hardening_tests {
    use super::*;
    use legato_protocol::{
        AttentionDecisionAction, AttentionOption, AttentionSummaryState, IsolationMode,
        WorkspaceMode,
    };

    #[test]
    fn similar_commands_require_a_complete_and_simple_signature() {
        let evidence = serde_json::json!({"harness":"claude","tool_name":"Bash","command":"cargo test -p cli","cwd":"/project"});
        let signature = permission_similarity_signature(&evidence);
        assert!(signature.is_some());
        for (key, value) in [
            ("command", "cargo test; echo x"),
            ("cwd", "/project/sub"),
            ("harness", "codex"),
            ("command", ""),
            ("cwd", ""),
        ] {
            let mut other = evidence.clone();
            other[key] = value.into();
            assert_ne!(permission_similarity_signature(&other), signature);
        }
    }

    #[tokio::test]
    async fn blocked_guard_and_delivery_lock_enforce_invariants()
    -> Result<(), Box<dyn std::error::Error>> {
        let store = Store::open_in_memory()?;
        let ws = store.create_workspace(
            "W2",
            "/tmp/w2",
            WorkspaceMode::Engineering,
            IsolationMode::WorktreeCow,
        )?;
        let thr = store.create_thread(&ws.id, None, "Guard Test", WorkspaceMode::Engineering)?;
        let (tx, _rx) = tokio::sync::broadcast::channel(64);
        let bus = AttentionBus::new(store.clone(), EventPublisher::new(store.clone(), tx));

        assert!(!bus.is_blocked_guarded(&thr.id).await);
        bus.record_blocked_guard(&thr.id).await;
        assert!(bus.is_blocked_guarded(&thr.id).await);

        let (item, rx) = bus
            .raise_blocking_with_waiter(
                NewAttentionItem {
                    kind: AttentionKind::Permission,
                    workspace_id: ws.id.clone(),
                    workspace_name: ws.name.clone(),
                    thread_id: thr.id.clone(),
                    thread_title: thr.title.clone(),
                    run_id: None,
                    node_id: None,
                    agent_id: Some("claude".to_owned()),
                    slot_key: None,
                    slot_label: None,
                    group_key: None,
                    title: "Allow bash".to_owned(),
                    question: "Run echo hi?".to_owned(),
                    consequence: "Executes shell command".to_owned(),
                    evidence_json: serde_json::json!({"command":"echo hi"}).to_string(),
                    options: vec![AttentionOption {
                        id: "allow".to_owned(),
                        label: "Allow".to_owned(),
                        description: None,
                        action: Some("allow".to_owned()),
                        high_impact: false,
                    }],
                    original_input: "say hi".to_owned(),
                    summary: None,
                    summary_state: AttentionSummaryState::None,
                    resolver_ref: None,
                },
                true,
            )
            .await?;
        assert_eq!(item.seen_at, None);
        let seen_res = bus.mark_seen(std::slice::from_ref(&item.id))?;
        assert_eq!(seen_res.updated_count, 1);
        let refreshed = store.get_attention_item(&item.id)?;
        assert!(refreshed.seen_at.is_some());

        let receiver = tokio::spawn(async move {
            let env = rx.await?;
            let override_cmd = env.decision.command_override.clone();
            let _ = env.ack_tx.send(Ok(NoteDeliveryMode::InlineWithResponse));
            Ok::<Option<String>, oneshot::error::RecvError>(override_cmd)
        });

        let p1 = AttentionResolveParams {
            item_id: item.id.clone(),
            client_request_id: "req_1".to_owned(),
            expected_version: refreshed.version,
            action: AttentionDecisionAction::Allow,
            selected_option_ids: vec!["allow".to_owned()],
            answer_text: None,
            note: Some("safe".to_owned()),
            chosen_node_id: None,
            decided_by: None,
            command_override: Some("echo hi --safe".to_owned()),
            exit_plan_action: None,
        };
        let p2 = AttentionResolveParams {
            client_request_id: "req_2".to_owned(),
            ..p1.clone()
        };
        // Concurrent resolves serialize on the per-item delivery lock: one wins, one gets conflict!
        let (r1, r2) = tokio::join!(bus.resolve(p1, None), bus.resolve(p2, None));
        let res1 = r1?;
        let res2 = r2?;
        assert!(res1.conflict != res2.conflict);
        let delivered_cmd = receiver.await??;
        assert_eq!(delivered_cmd.as_deref(), Some("echo hi --safe"));
        Ok(())
    }
}
