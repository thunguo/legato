pub use crate::infra::attention_bus::{AttentionBus, ExternalDeliveryFn};

use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    AttentionAskParams, AttentionAskResult, AttentionDecision, AttentionDecisionAction,
    AttentionItem, AttentionKind, AttentionListParams, AttentionListResult,
    AttentionMarkReadResult, AttentionMarkSeenResult, AttentionResolveParams,
    AttentionResolveResult, AttentionRewriteCommandParams, AttentionRewriteCommandResult,
    AttentionStatus, ErrorCode, FailoverOfferEvent, FuseStrategy, NoteDeliveryMode, PushEvent,
    RpcError, RunFuseParams, RunHandoffContinueParams,
};

use crate::execution::engine::RunEngine;
use crate::services::run::RunService;

/// Application-level Inbox & Attention Bus facade coordinating live waiters,
/// external delivery targets (`HumanGate`, `FailoverOffer`, `CandidatePick`),
/// follow-up asks, and summary retries.
#[derive(Debug, Clone)]
pub struct AttentionService {
    bus: Arc<AttentionBus>,
    store: Store,
    run_engine: Arc<RunEngine>,
    run_service: Arc<RunService>,
}

impl AttentionService {
    #[must_use]
    pub fn new(
        bus: Arc<AttentionBus>,
        store: Store,
        run_engine: Arc<RunEngine>,
        run_service: Arc<RunService>,
    ) -> Self {
        Self {
            bus,
            store,
            run_engine,
            run_service,
        }
    }

    pub async fn list(&self, params: AttentionListParams) -> Result<AttentionListResult, RpcError> {
        let (items, actionable_count, unread_activity_count) = self
            .store
            .run_read(move |s| {
                let items = s.list_attention_items(&params)?;
                let actionable_count = s.count_actionable_attention()?;
                let unread_activity_count = s.count_unread_activity()?;
                Ok((items, actionable_count, unread_activity_count))
            })
            .await
            .map_err(RpcError::from)?;
        let latest_seq = self.bus.publisher().latest_seq();
        Ok(AttentionListResult {
            items,
            actionable_count,
            unread_activity_count,
            latest_seq,
        })
    }

    pub async fn get(&self, item_id: &str) -> Result<AttentionItem, RpcError> {
        let id = item_id.to_owned();
        self.store
            .run_read(move |s| s.get_attention_item(&id))
            .await
            .map_err(RpcError::from)
    }

    pub async fn mark_read(
        &self,
        item_ids: Vec<String>,
    ) -> Result<AttentionMarkReadResult, RpcError> {
        let (updated_count, unread_activity_count, changed) = self
            .store
            .run_write(move |s| {
                let (updated_count, unread_activity_count) = s.mark_attention_read(&item_ids)?;
                let mut changed = Vec::with_capacity(item_ids.len());
                for id in &item_ids {
                    if let Ok(item) = s.get_attention_item(id) {
                        changed.push(item);
                    }
                }
                Ok((updated_count, unread_activity_count, changed))
            })
            .await
            .map_err(RpcError::from)?;
        for item in changed {
            self.bus.publisher().emit(PushEvent::AttentionChanged(item));
        }
        Ok(AttentionMarkReadResult {
            updated_count,
            unread_activity_count,
        })
    }

    pub async fn mark_seen(
        &self,
        item_ids: Vec<String>,
    ) -> Result<AttentionMarkSeenResult, RpcError> {
        let (updated_count, changed) = self
            .store
            .run_write(move |s| {
                let updated_count = s.mark_attention_seen(&item_ids)?;
                let mut changed = Vec::with_capacity(item_ids.len());
                for id in &item_ids {
                    if let Ok(item) = s.get_attention_item(id) {
                        changed.push(item);
                    }
                }
                Ok((updated_count, changed))
            })
            .await
            .map_err(RpcError::from)?;
        for item in changed {
            self.bus.publisher().emit(PushEvent::AttentionChanged(item));
        }
        Ok(AttentionMarkSeenResult { updated_count })
    }

    /// Rewrite or tighten a proposed shell command inside a permission card using `L0 SmallModel`.
    pub async fn rewrite_command(
        &self,
        params: AttentionRewriteCommandParams,
    ) -> Result<AttentionRewriteCommandResult, RpcError> {
        let orig = params.original_command.trim();
        let instr = params.instruction.trim();
        if orig.is_empty() || instr.is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "original_command and instruction are required",
            ));
        }

        #[derive(serde::Deserialize)]
        struct RawRewrite {
            rewritten_command: String,
            #[serde(default)]
            rationale: String,
        }
        let sys = "You are a careful Unix shell engineer rewriting a pending command per the user's safety instruction.\n\
                   Return strict JSON: {\"rewritten_command\":\"...\",\"rationale\":\"...\"}. Output ONLY a single safe shell command.";
        let user_prompt =
            format!("Original command:\n{orig}\n\nUser modification request:\n{instr}\n");
        if let Ok(raw) = self
            .run_engine
            .small_model()
            .generate_json::<RawRewrite>(sys, &user_prompt)
            .await
            && !raw.rewritten_command.trim().is_empty()
        {
            return Ok(AttentionRewriteCommandResult {
                rewritten_command: raw.rewritten_command.trim().to_owned(),
                rationale: if raw.rationale.trim().is_empty() {
                    "Rewritten by SmallModel".to_owned()
                } else {
                    raw.rationale.trim().to_owned()
                },
            });
        }

        // Clean deterministic safety fallback when SmallModel is offline (e.g. dry-run / read-only tightening).
        let lower_instr = instr.to_ascii_lowercase();
        let (rewritten, rationale) = if lower_instr.contains("dry") || lower_instr.contains("预览")
        {
            if orig.contains("rm ") {
                (
                    orig.replace("rm -rf ", "ls -la ")
                        .replace("rm -r ", "ls -la "),
                    "Converted destructive remove to dry-run listing (`ls -la`).".to_owned(),
                )
            } else if !orig.contains("--dry-run") {
                (
                    format!("{orig} --dry-run"),
                    "Appended `--dry-run` flag per user instruction.".to_owned(),
                )
            } else {
                (
                    orig.to_owned(),
                    "Command already includes `--dry-run`.".to_owned(),
                )
            }
        } else {
            (
                orig.to_owned(),
                "SmallModel unavailable offline — edit the command directly above before allowing."
                    .to_owned(),
            )
        };
        Ok(AttentionRewriteCommandResult {
            rewritten_command: rewritten,
            rationale,
        })
    }

    pub async fn ask(&self, params: AttentionAskParams) -> Result<AttentionAskResult, RpcError> {
        self.run_engine.ask_followup(params).await
    }

    pub async fn retry_summary(&self, item_id: &str) -> Result<AttentionItem, RpcError> {
        self.run_engine.retry_item_summary(item_id).await
    }

    pub async fn resolve(
        self: &Arc<Self>,
        mut params: AttentionResolveParams,
    ) -> Result<AttentionResolveResult, RpcError> {
        // A draining gate no longer has a live waiter. Keep it pending for reattachment
        // instead of consuming its decision in the delivery outbox during shutdown.
        if self.run_engine.is_draining() {
            let id = params.item_id.clone();
            if self
                .store
                .run_read(move |s| s.get_attention_item(&id))
                .await?
                .kind
                == AttentionKind::HumanGate
            {
                return Err(
                    RpcError::new(ErrorCode::DaemonUpgrading, "retry approval after upgrade")
                        .retryable(true),
                );
            }
        }
        // An edited approval is specific to this request. Never apply it to pending
        // siblings of the original command or persist it as a session grant.
        if params.action == AttentionDecisionAction::AllowSimilar
            && params
                .command_override
                .as_deref()
                .is_some_and(|command| !command.trim().is_empty())
        {
            params.action = AttentionDecisionAction::Allow;
            params.selected_option_ids.clear();
        }
        let svc = Arc::clone(self);
        let external: ExternalDeliveryFn = Box::new(move |item, decision| {
            let s = Arc::clone(&svc);
            Box::pin(async move { s.deliver_external(item, decision).await })
        });
        let result = self.bus.resolve(params, Some(external)).await?;

        // If delivery succeeded and the user's supplementary note could not be sent inline
        // with the protocol response, dispatch/queue it as the next user message in the thread.
        if !result.conflict
            && !result.idempotent_replay
            && result.item.status == AttentionStatus::Resolved
            && let Some(dec) = &result.item.decision
            && dec.note_delivery == NoteDeliveryMode::QueuedAsNextMessage
            && let Some(note) = dec.note.as_deref()
            && !note.trim().is_empty()
        {
            self.run_engine
                .enqueue_supplementary_note(
                    &result.item.thread_id,
                    note.to_owned(),
                    result.item.agent_id.clone(),
                    None,
                )
                .await;
        }
        Ok(result)
    }

    /// Retry pending/failed `attention_outbox` records (called periodically by L4 cooperative worker).
    /// Items whose target is already terminal (`resolved`/`expired`) or that exceeded max attempts
    /// are settled cleanly so no outbox row loops forever.
    pub async fn retry_pending_outbox(self: &Arc<Self>) -> usize {
        const MAX_OUTBOX_ATTEMPTS: i64 = 5;
        let entries = match self.store.run_read(|s| s.list_pending_outbox()).await {
            Ok(v) => v,
            Err(_) => return 0,
        };
        let mut retried = 0usize;
        for entry in entries {
            if entry.attempts >= MAX_OUTBOX_ATTEMPTS {
                continue;
            }
            let iid = entry.item_id.clone();
            let Ok(item) = self
                .store
                .run_read(move |s| s.get_attention_item(&iid))
                .await
            else {
                continue;
            };
            if matches!(
                item.status,
                AttentionStatus::Resolved | AttentionStatus::Expired
            ) {
                let oid = entry.id.clone();
                let item_id = item.id.clone();
                let _ = self
                    .store
                    .run_write(move |s| s.mark_outbox_delivered(&oid, &item_id))
                    .await;
                continue;
            }
            let Ok(decision) = serde_json::from_str::<AttentionDecision>(&entry.payload_json)
            else {
                continue;
            };
            let svc = Arc::clone(self);
            let external: ExternalDeliveryFn = Box::new(move |it, dec| {
                let s = Arc::clone(&svc);
                Box::pin(async move { s.deliver_external(it, dec).await })
            });
            if let Ok(true) = self
                .bus
                .retry_outbox_delivery(&entry.id, &item, decision, Some(&external))
                .await
            {
                retried += 1;
            }
        }
        retried
    }

    async fn deliver_external(
        &self,
        item: AttentionItem,
        decision: AttentionDecision,
    ) -> Result<NoteDeliveryMode, String> {
        let has_note = decision
            .note
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        match item.kind {
            AttentionKind::HumanGate => {
                let run_id = item
                    .run_id
                    .as_deref()
                    .ok_or_else(|| "human_gate missing run_id".to_owned())?;
                let node_id = item
                    .node_id
                    .as_deref()
                    .or(item.resolver_ref.as_deref())
                    .ok_or_else(|| "human_gate missing node_id".to_owned())?;
                let approved = matches!(
                    decision.action,
                    AttentionDecisionAction::Allow | AttentionDecisionAction::AllowSimilar
                );
                self.run_engine
                    .resume_reattached_dag_gate(run_id, node_id, approved, decision.note.as_deref())
                    .await
                    .map_err(|e| e.detail)?;
                Ok(if has_note {
                    NoteDeliveryMode::InlineWithResponse
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::FailoverOffer => {
                if matches!(
                    decision.action,
                    AttentionDecisionAction::AcceptFailover | AttentionDecisionAction::Allow
                ) {
                    let offer: FailoverOfferEvent = serde_json::from_str(&item.evidence_json)
                        .map_err(|e| format!("invalid failover_offer evidence: {e}"))?;
                    self.run_engine
                        .handoff_continue(RunHandoffContinueParams {
                            run_id: offer.run_id,
                            target_slot: offer.suggested_slot,
                        })
                        .await
                        .map_err(|e| e.detail)?;
                }
                Ok(if has_note {
                    NoteDeliveryMode::QueuedAsNextMessage
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::CandidatePick => {
                if decision.action == AttentionDecisionAction::ChooseCandidate
                    && let Some(run_id) = item.run_id.as_deref()
                {
                    let chosen_node = decision
                        .chosen_node_id
                        .clone()
                        .or_else(|| decision.selected_option_ids.first().cloned());
                    if let Some(node_id) = chosen_node {
                        let rid = run_id.to_owned();
                        let patches = self
                            .store
                            .run_read(move |s| s.list_patches_for_run(&rid))
                            .await
                            .unwrap_or_default();
                        if let Some(patch) = patches
                            .into_iter()
                            .find(|p| p.node_id.as_deref() == Some(node_id.as_str()))
                        {
                            self.run_service
                                .fuse(RunFuseParams {
                                    source_run_id: run_id.to_owned(),
                                    strategy: FuseStrategy::AdoptCandidate,
                                    adopt_patch_id: Some(patch.id),
                                    adopt_node_id: Some(node_id.clone()),
                                    file_picks: Vec::new(),
                                    hunk_picks: Vec::new(),
                                    verify_before_apply: None,
                                    synthesizer: None,
                                    instructions: None,
                                    apply_immediately: true,
                                })
                                .await
                                .map_err(|e| e.detail)?;
                        }
                    }
                }
                Ok(if has_note {
                    NoteDeliveryMode::QueuedAsNextMessage
                } else {
                    NoteDeliveryMode::None
                })
            }
            AttentionKind::Permission
            | AttentionKind::Question
            | AttentionKind::McpToolApproval
            | AttentionKind::McpElicitation
            | AttentionKind::McpSampling => Err(
                "target execution process is no longer active; cannot deliver decision".to_owned(),
            ),
            AttentionKind::RunInterrupted
            | AttentionKind::RunCompleted
            | AttentionKind::RunFailed
            | AttentionKind::HandoffDone => {
                Err("activity notification does not accept an approval decision".to_owned())
            }
        }
    }

    /// Inject a structured notification or blocking check from `legato notify` / scripts.
    pub async fn notify(
        &self,
        params: legato_protocol::AttentionNotifyParams,
    ) -> Result<AttentionItem, RpcError> {
        if params.title.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "notification title must not be empty",
            ));
        }
        let ws_id = params.workspace_id.unwrap_or_else(|| "cli".to_owned());
        let tid = params.thread_id.unwrap_or_else(|| "cli".to_owned());
        let kind = if params.blocking {
            AttentionKind::HumanGate
        } else {
            AttentionKind::RunCompleted
        };
        self.bus.raise(legato_db::NewAttentionItem {
            kind,
            workspace_id: ws_id.clone(),
            workspace_name: if ws_id == "cli" {
                "CLI".to_owned()
            } else {
                ws_id
            },
            thread_id: tid,
            thread_title: params.title.trim().to_owned(),
            run_id: None,
            node_id: None,
            agent_id: Some("cli".to_owned()),
            slot_key: None,
            slot_label: Some("legato notify".to_owned()),
            group_key: None,
            title: params.title.trim().to_owned(),
            question: params.body.trim().to_owned(),
            consequence: String::new(),
            evidence_json: serde_json::json!({ "source": "legato_cli_notify" }).to_string(),
            options: Vec::new(),
            original_input: params.body.trim().to_owned(),
            summary: None,
            summary_state: legato_protocol::AttentionSummaryState::None,
            resolver_ref: None,
        })
    }
}
