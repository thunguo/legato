#[cfg(test)]
mod p4_effects_rollback;
mod title;

use std::path::PathBuf;
use std::sync::Arc;

use legato_db::Store;
use legato_protocol::{
    AttentionListParams, ErrorCode, LedgerConstraint, LedgerDecision, MessageRole, NodeArtifact,
    PushEvent, QueuedMessageStatus, QueuedThreadMessage, RollbackMode, RpcError, Thread,
    ThreadContextReceiptParams, ThreadContextReceiptResult, ThreadCreateParams, ThreadLedger,
    ThreadLedgerGetParams, ThreadLedgerGetResult, ThreadListParams, ThreadListResult,
    ThreadQueueDeleteParams, ThreadQueueDeleteResult, ThreadQueueEvent, ThreadQueueMessageParams,
    ThreadQueueReorderParams, ThreadQueueReorderResult, ThreadQueueUpdateParams,
    ThreadRenameParams, ThreadRollbackParams, ThreadRollbackPreviewResult, ThreadRollbackResult,
    ThreadSearchResult, ThreadSnapshot, ThreadSummarizeContinueParams,
    ThreadSummarizeContinueResult, TitleSource,
};
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::execution::isolation::restore_snapshot;
use crate::execution::ledger::append_negative_lesson_to_ledger;
use crate::infra::{EventPublisher, SmallModel};

/// Single source of truth for thread lifecycle, snapshots, FTS5 search, Layer 1 ledger,
/// silent message queue (D7), 3-state rollback (D13/G9), and read-only artifact lookup (G3).
/// Shared by both JSON-RPC (`rpc/thread.rs`) and built-in MCP tools (`legato_get_thread_context`,
/// `legato_search_threads`, `legato_read_artifact`) without creating any dependency cycle.
#[derive(Debug)]
pub struct ThreadService {
    store: Store,
    publisher: EventPublisher,
    small_model: Arc<SmallModel>,
    title_updates: Mutex<()>,
}

impl ThreadService {
    #[must_use]
    pub fn new(store: Store, publisher: EventPublisher, small_model: Arc<SmallModel>) -> Self {
        Self {
            store,
            publisher,
            small_model,
            title_updates: Mutex::new(()),
        }
    }

    pub async fn list(&self, params: ThreadListParams) -> Result<ThreadListResult, RpcError> {
        let threads = self
            .store
            .run_read(move |s| {
                s.list_threads(params.workspace_id.as_deref(), params.include_archived)
            })
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadListResult { threads })
    }

    /// None is reserved for the stage worker catching up to currently active threads.
    pub(crate) async fn list_previews(
        &self,
        ids: Option<Vec<String>>,
    ) -> Result<Vec<legato_protocol::ThreadPreview>, RpcError> {
        Ok(self
            .store
            .run_read(move |store| store.thread_previews(ids.as_deref()))
            .await?)
    }

    pub(crate) async fn update_stage_summary(
        &self,
        thread_id: String,
        run_id: String,
        epoch: i64,
        summary: String,
        is_final: bool,
    ) -> Result<bool, RpcError> {
        let tid = thread_id.clone();
        let rid = run_id.clone();
        let saved = self
            .store
            .run_write(move |s| s.update_stage_summary(&tid, &rid, epoch, &summary, is_final))
            .await?;
        if saved {
            self.publisher.emit(PushEvent::ThreadStageSummaryChanged(
                legato_protocol::ThreadStageSummaryChanged { thread_id, run_id },
            ));
        }
        Ok(saved)
    }

    pub async fn create(&self, params: ThreadCreateParams) -> Result<Thread, RpcError> {
        let thread = self
            .store
            .run_write(move |s| {
                let (title, source) = if params.title_is_placeholder {
                    (title::placeholder(&params.title), TitleSource::Placeholder)
                } else {
                    (params.title.trim().to_owned(), TitleSource::Manual)
                };
                s.create_thread_with_source(
                    &params.workspace_id,
                    params.project_id.as_deref(),
                    if title.is_empty() {
                        "Untitled Thread"
                    } else {
                        &title
                    },
                    params.mode,
                    source,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::ThreadUpdated(thread.clone()));
        Ok(thread)
    }

    pub async fn rename(&self, params: ThreadRenameParams) -> Result<Thread, RpcError> {
        self.update_title(params.thread_id, params.title, TitleSource::Manual)
            .await?
            .ok_or_else(|| RpcError::new(ErrorCode::NotFound, "thread not found"))
    }

    pub(crate) async fn auto_generate_title(&self, thread_id: String, input: String) {
        let id = thread_id.clone();
        // Check before sending any text, then guard the write again in SQLite.
        let source = self
            .store
            .run_read(move |s| Ok(s.get_thread(&id)?.title_source))
            .await;
        if !matches!(source, Ok(TitleSource::Placeholder)) {
            return;
        }
        if let Some(title) = title::generate(&self.small_model, &input).await
            && self
                .update_title(thread_id, title, TitleSource::Generated)
                .await
                .is_err()
        {
            tracing::warn!("could not persist generated thread title");
        }
    }

    async fn update_title(
        &self,
        thread_id: String,
        title: String,
        source: TitleSource,
    ) -> Result<Option<Thread>, RpcError> {
        if title.trim().is_empty() || title.trim().chars().any(char::is_control) {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "expected a non-empty, single-line title",
            ));
        }
        // Preserve publication order across simultaneous rename and generation.
        // No title lock is held during inference.
        let _guard = self.title_updates.lock().await;
        let updated = self
            .store
            .run_write(move |s| s.update_thread_title(&thread_id, title.trim(), source))
            .await?;
        if let Some(thread) = &updated {
            self.publisher
                .emit(PushEvent::ThreadUpdated(thread.clone()));
        }
        Ok(updated)
    }

    pub async fn get_snapshot(&self, thread_id: &str) -> Result<ThreadSnapshot, RpcError> {
        let tid = thread_id.to_owned();
        self.store
            .run_read(move |s| {
                let thread = s.get_thread(&tid)?;
                let messages = s.list_messages(&tid)?;
                let runs = s.list_runs(&tid)?;
                let nodes = s.list_run_nodes_for_thread(&tid)?;
                let patches = s.list_patches(&tid)?;
                let attention_items = s.list_attention_items(&AttentionListParams {
                    thread_id: Some(tid.clone()),
                    include_resolved: true,
                    ..Default::default()
                })?;
                let ledger = s.get_latest_thread_ledger(&tid)?;
                let discussions = s.list_discussion_rooms(&tid)?;
                let worktree_leases = s.list_worktree_leases_for_thread(&tid)?;
                let queued_messages = s.list_queued_thread_messages(&tid)?;
                let node_artifacts = s.list_node_artifacts_for_thread(&tid)?;
                Ok(ThreadSnapshot {
                    thread,
                    messages,
                    runs,
                    nodes,
                    patches,
                    attention_items,
                    ledger,
                    discussions,
                    worktree_leases,
                    queued_messages,
                    node_artifacts,
                })
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn search(&self, query: &str, limit: u32) -> Result<ThreadSearchResult, RpcError> {
        let q = query.to_owned();
        let hits = self
            .store
            .run_read(move |s| s.search_messages(&q, limit))
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadSearchResult { hits })
    }

    pub async fn ledger_get(
        &self,
        params: ThreadLedgerGetParams,
    ) -> Result<ThreadLedgerGetResult, RpcError> {
        let ledger = self
            .store
            .run_read(move |s| match params.rev {
                Some(rev) => s.get_thread_ledger_at_rev(&params.thread_id, rev),
                None => s.get_latest_thread_ledger(&params.thread_id),
            })
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadLedgerGetResult { ledger })
    }

    pub async fn queue_message(
        &self,
        params: ThreadQueueMessageParams,
    ) -> Result<QueuedThreadMessage, RpcError> {
        let tid = params.thread_id.clone();
        let item = self
            .store
            .run_write(move |s| {
                s.enqueue_composer_message(
                    &params.thread_id,
                    &params.prompt,
                    params.user_input.as_deref(),
                    &params.agents,
                    &params.references,
                    params.board_enabled.unwrap_or_default(),
                    params.drawing,
                )
            })
            .await
            .map_err(RpcError::from)?;
        self.emit_queue_update(&tid).await;
        Ok(item)
    }

    pub async fn queue_update(
        &self,
        params: ThreadQueueUpdateParams,
    ) -> Result<QueuedThreadMessage, RpcError> {
        let next_status = if params.promote_to_steer {
            Some(QueuedMessageStatus::PromotedToSteer)
        } else {
            None
        };
        let item = self
            .store
            .run_write(move |s| {
                s.update_queued_thread_message(&params.id, params.prompt.as_deref(), next_status)
            })
            .await
            .map_err(RpcError::from)?;
        self.emit_queue_update(&item.thread_id).await;
        Ok(item)
    }

    pub async fn queue_delete(
        &self,
        params: ThreadQueueDeleteParams,
    ) -> Result<ThreadQueueDeleteResult, RpcError> {
        let thread_id = self
            .store
            .run_write(move |s| s.delete_queued_thread_message(&params.id))
            .await
            .map_err(RpcError::from)?;
        if let Some(ref tid) = thread_id {
            self.emit_queue_update(tid).await;
            Ok(ThreadQueueDeleteResult {
                deleted: true,
                thread_id: tid.clone(),
            })
        } else {
            Ok(ThreadQueueDeleteResult {
                deleted: false,
                thread_id: String::new(),
            })
        }
    }

    pub async fn queue_reorder(
        &self,
        params: ThreadQueueReorderParams,
    ) -> Result<ThreadQueueReorderResult, RpcError> {
        let tid = params.thread_id.clone();
        let ordered = params.ordered_ids;
        let items = self
            .store
            .run_write(move |s| s.reorder_thread_queue(&tid, &ordered))
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::ThreadQueueUpdated(ThreadQueueEvent {
                thread_id: params.thread_id.clone(),
                items: items.clone(),
            }));
        Ok(ThreadQueueReorderResult {
            thread_id: params.thread_id,
            items,
        })
    }

    pub async fn context_receipt(
        &self,
        params: ThreadContextReceiptParams,
    ) -> Result<ThreadContextReceiptResult, RpcError> {
        let receipt = self
            .store
            .run_read(move |s| {
                s.get_latest_context_receipt(&params.thread_id, params.run_id.as_deref())
            })
            .await
            .map_err(RpcError::from)?;
        Ok(ThreadContextReceiptResult { receipt })
    }

    /// Compress the current thread's Ledger + recent turns into a structured handoff packet and
    /// open a clean adjacent continuation thread pre-seeded with rev-1 `ThreadLedger`.
    pub async fn summarize_continue(
        &self,
        params: ThreadSummarizeContinueParams,
    ) -> Result<ThreadSummarizeContinueResult, RpcError> {
        let tid = params.thread_id.clone();
        let (source_thread, latest_ledger, messages, patches) = self
            .store
            .run_read(move |s| {
                let thread = s.get_thread(&tid)?;
                let ledger = s.get_latest_thread_ledger(&tid)?;
                let messages = s.list_messages(&tid)?;
                let patches = s.list_patches(&tid)?;
                Ok((thread, ledger, messages, patches))
            })
            .await
            .map_err(RpcError::from)?;

        let char_budget = params.token_budget.unwrap_or(2_400).clamp(400, 12_000) * 4;
        let mut digest = String::new();
        if let Some(ref ledger) = latest_ledger {
            digest.push_str(&crate::execution::ledger::format_ledger_markdown(ledger));
            digest.push('\n');
        }
        digest.push_str("## Recent Messages\n");
        for msg in messages.iter().rev().take(12).rev() {
            let role = match msg.role {
                MessageRole::User => "User",
                MessageRole::Assistant => msg.agent_id.as_deref().unwrap_or("Assistant"),
                MessageRole::System => "System",
                MessageRole::Tool => "Tool",
            };
            let snippet: String = msg.content_md.chars().take(600).collect();
            digest.push_str(&format!("### [{role}]\n{snippet}\n\n"));
        }
        if !patches.is_empty() {
            digest.push_str("## Recent Patches\n");
            for p in patches.iter().rev().take(5).rev() {
                let files: Vec<&str> = p.files_changed.iter().map(|f| f.path.as_str()).collect();
                digest.push_str(&format!(
                    "- {} ({:?}): {}\n",
                    p.title,
                    p.verification_status,
                    files.join(", ")
                ));
            }
        }
        let bounded_digest: String = digest.chars().take(char_budget).collect();

        #[derive(Debug, Deserialize)]
        struct SummarizeContinueDraft {
            #[serde(default)]
            title: Option<String>,
            #[serde(default)]
            goal_md: String,
            #[serde(default)]
            summary_md: String,
            #[serde(default)]
            decisions: Vec<String>,
            #[serde(default)]
            constraints: Vec<String>,
            #[serde(default)]
            open_questions: Vec<String>,
        }

        let target_hint = params
            .target_agent_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("any agent");
        let sys = "You produce a concise, factual engineering handoff packet so a fresh coding session can continue immediately without losing decisions, file paths, or open tasks. Return strict JSON with keys: title, goal_md, summary_md, decisions (string[]), constraints (string[]), open_questions (string[]).";
        let usr = format!(
            "Source thread title: {}\nTarget agent: {}\n\n{}",
            source_thread.title, target_hint, bounded_digest
        );
        let parsed = self
            .small_model
            .generate_json::<SummarizeContinueDraft>(sys, &usr)
            .await
            .ok()
            .filter(|d| !d.summary_md.trim().is_empty());

        let (new_title, goal_md, handoff_summary_md, decisions, constraints, open_questions) =
            if let Some(draft) = parsed {
                let title = draft
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{} (续)", source_thread.title));
                let goal = if draft.goal_md.trim().is_empty() {
                    latest_ledger
                        .as_ref()
                        .map(|l| l.goal_md.clone())
                        .unwrap_or_else(|| source_thread.title.clone())
                } else {
                    draft.goal_md.trim().to_owned()
                };
                let now_ts = chrono::Utc::now().timestamp_millis();
                let decs = draft
                    .decisions
                    .into_iter()
                    .enumerate()
                    .filter(|(_, s)| !s.trim().is_empty())
                    .map(|(idx, title)| LedgerDecision {
                        id: format!("dec_handoff_{now_ts}_{idx}"),
                        title,
                        rationale: "Carried over via Summarize & Continue".to_owned(),
                        source_run_id: None,
                        created_at: now_ts,
                    })
                    .collect();
                let cons = draft
                    .constraints
                    .into_iter()
                    .enumerate()
                    .filter(|(_, s)| !s.trim().is_empty())
                    .map(|(idx, rule)| LedgerConstraint {
                        id: format!("con_handoff_{now_ts}_{idx}"),
                        rule,
                        negative_lesson: false,
                        source_run_id: None,
                        created_at: now_ts,
                    })
                    .collect();
                (
                    title,
                    goal,
                    draft.summary_md.trim().to_owned(),
                    decs,
                    cons,
                    draft.open_questions,
                )
            } else {
                // Deterministic structured fallback from ThreadLedger + recent turns
                let title = format!("{} (续)", source_thread.title);
                let goal = latest_ledger
                    .as_ref()
                    .map(|l| l.goal_md.clone())
                    .filter(|g| !g.trim().is_empty())
                    .unwrap_or_else(|| source_thread.title.clone());
                let mut md = format!(
                    "## Handoff from `{}`\n\n**Goal**: {goal}\n\n",
                    source_thread.title
                );
                if let Some(ref ledger) = latest_ledger {
                    if !ledger.decisions.is_empty() {
                        md.push_str("### Key Decisions\n");
                        for d in &ledger.decisions {
                            md.push_str(&format!("- {}\n", d.title));
                        }
                        md.push('\n');
                    }
                    if !ledger.open_questions.is_empty() {
                        md.push_str("### Open Questions / Next Steps\n");
                        for q in &ledger.open_questions {
                            md.push_str(&format!("- {q}\n"));
                        }
                        md.push('\n');
                    }
                }
                if let Some(last_assistant) = messages
                    .iter()
                    .rev()
                    .find(|m| m.role == MessageRole::Assistant && !m.content_md.trim().is_empty())
                {
                    let tail: String = last_assistant.content_md.chars().take(1_200).collect();
                    md.push_str(&format!("### Latest Context\n{tail}\n"));
                }
                (
                    title,
                    goal,
                    md,
                    latest_ledger
                        .as_ref()
                        .map(|l| l.decisions.clone())
                        .unwrap_or_default(),
                    latest_ledger
                        .as_ref()
                        .map(|l| l.constraints.clone())
                        .unwrap_or_default(),
                    latest_ledger
                        .as_ref()
                        .map(|l| l.open_questions.clone())
                        .unwrap_or_default(),
                )
            };

        let ws_id = source_thread.workspace_id.clone();
        let proj_id = source_thread.project_id.clone();
        let mode = source_thread.mode;
        let anchors = latest_ledger
            .as_ref()
            .map(|l| l.verified_anchors.clone())
            .unwrap_or_default();
        let changes_digest = latest_ledger
            .as_ref()
            .map(|l| l.changes_digest.clone())
            .unwrap_or_default();
        let ws_fp = latest_ledger
            .as_ref()
            .and_then(|l| l.workspace_fingerprint.clone());
        let summary_clone = handoff_summary_md.clone();

        let (new_thread, new_ledger, handoff_msg) = self
            .store
            .run_write(move |s| {
                let thr = s.create_thread_with_source(
                    &ws_id,
                    proj_id.as_deref(),
                    &new_title,
                    mode,
                    TitleSource::Generated,
                )?;
                let msg = s.append_tagged_message(
                    &thr.id,
                    None,
                    None,
                    MessageRole::System,
                    None,
                    &summary_clone,
                    Some("handoff_summary"),
                )?;
                let ledger = ThreadLedger {
                    thread_id: thr.id.clone(),
                    rev: 1,
                    parent_rev: None,
                    source_run_id: None,
                    source_shape: None,
                    goal_md,
                    acceptance_criteria: latest_ledger
                        .map(|l| l.acceptance_criteria)
                        .unwrap_or_default(),
                    blocked_reason: None,
                    decisions,
                    constraints,
                    verified_anchors: anchors,
                    changes_digest,
                    open_questions,
                    workspace_fingerprint: ws_fp,
                    created_at: chrono::Utc::now().timestamp_millis(),
                };
                let saved_ledger = s.insert_thread_ledger(&ledger)?;
                Ok((thr, saved_ledger, msg))
            })
            .await
            .map_err(RpcError::from)?;

        self.publisher
            .emit(PushEvent::ThreadUpdated(new_thread.clone()));
        self.publisher.emit(PushEvent::MessageCreated(handoff_msg));
        self.publisher
            .emit(PushEvent::ThreadLedgerUpdated(new_ledger));

        Ok(ThreadSummarizeContinueResult {
            new_thread,
            handoff_summary_md,
            source_thread_id: source_thread.id,
        })
    }

    async fn emit_queue_update(&self, thread_id: &str) {
        let tid = thread_id.to_owned();
        if let Ok(items) = self
            .store
            .run_read(move |s| s.list_queued_thread_messages(&tid))
            .await
        {
            self.publisher
                .emit(PushEvent::ThreadQueueUpdated(ThreadQueueEvent {
                    thread_id: thread_id.to_owned(),
                    items,
                }));
        }
    }

    pub async fn rollback_preview(
        &self,
        params: ThreadRollbackParams,
    ) -> Result<ThreadRollbackPreviewResult, RpcError> {
        self.rollback_context().preview(params).await
    }

    pub async fn rollback(
        &self,
        params: ThreadRollbackParams,
    ) -> Result<ThreadRollbackResult, RpcError> {
        self.rollback_context().rollback(params).await
    }

    fn rollback_context(&self) -> RollbackContext<'_> {
        RollbackContext {
            store: &self.store,
            publisher: &self.publisher,
        }
    }
}

struct RollbackContext<'a> {
    store: &'a Store,
    publisher: &'a EventPublisher,
}

impl RollbackContext<'_> {
    async fn preview(
        &self,
        params: ThreadRollbackParams,
    ) -> Result<ThreadRollbackPreviewResult, RpcError> {
        Ok(self
            .store
            .run_read(move |s| {
                let irreversible_side_effects =
                    s.rollback_side_effects(&params.thread_id, &params.target_run_id)?;
                Ok(ThreadRollbackPreviewResult {
                    thread_id: params.thread_id,
                    target_run_id: params.target_run_id,
                    mode: params.mode,
                    irreversible_side_effects,
                })
            })
            .await?)
    }

    async fn publish_receipt(&self, result: &ThreadRollbackResult, target_run_id: &str) {
        use std::fmt::Write;
        let mut notice = match result.mode {
            RollbackMode::CodeOnlyKeepMemory => format!(
                "已仅回滚代码更改（恢复 {} 个文件，移除 {} 个文件），已保留对话与踩坑记录。",
                result.restored_files, result.removed_files,
            ),
            _ if result.irreversible_side_effects.is_empty() => return,
            RollbackMode::CodeAndChat => "已回滚代码与对话。".to_owned(),
            RollbackMode::ForkThread => "已创建对话分支。".to_owned(),
        };
        if !result.irreversible_side_effects.is_empty() {
            notice.push_str("\n以下外部操作无法自动撤回，结果未确认的操作请先核实：");
            for e in &result.irreversible_side_effects {
                let state = if e.status == legato_protocol::ExternalSideEffectStatus::Completed {
                    "已完成"
                } else {
                    "结果未确认"
                };
                let _ = write!(
                    notice,
                    "\n- {}（{state}）`{}`",
                    e.summary, e.idempotency_key
                );
            }
        }
        let tid = result
            .forked_thread_id
            .as_ref()
            .unwrap_or(&result.thread_id)
            .clone();
        let rid = result
            .forked_thread_id
            .is_none()
            .then(|| target_run_id.to_owned());
        match self
            .store
            .run_write(move |s| {
                s.append_tagged_message(
                    &tid,
                    rid.as_deref(),
                    None,
                    MessageRole::System,
                    None,
                    &notice,
                    Some("rollback_notice"),
                )
            })
            .await
        {
            Ok(msg) => {
                self.publisher.emit(PushEvent::MessageCreated(msg));
            }
            Err(err) => tracing::warn!(%err, "failed to persist rollback receipt"),
        }
    }

    async fn rollback(
        &self,
        params: ThreadRollbackParams,
    ) -> Result<ThreadRollbackResult, RpcError> {
        // Re-read on confirmation, even if the caller already obtained a preview.
        let preview = self.preview(params.clone()).await?;
        let result = self
            .apply(params, preview.irreversible_side_effects)
            .await?;
        self.publish_receipt(&result, &preview.target_run_id).await;
        Ok(result)
    }

    /// Three-state turn rollback (D13 / G9):
    /// - `CodeAndChat`: restores pre-run base snapshot, truncates messages & ThreadLedger after
    ///   target turn, and invalidates subsequent `main` `native_bindings` so HotResume never
    ///   resurrects rolled-back turns.
    /// - `CodeOnlyKeepMemory`: restores pre-run base snapshot ONLY, keeps chat history, and appends
    ///   a negative lesson to `ThreadLedger` so the next turn avoids repeating the rolled-back path.
    /// - `ForkThread`: clones messages & ThreadLedger up to `target_run_id` into a fresh thread.
    async fn apply(
        &self,
        params: ThreadRollbackParams,
        irreversible_side_effects: Vec<legato_protocol::ExternalSideEffect>,
    ) -> Result<ThreadRollbackResult, RpcError> {
        let tid = params.thread_id.clone();
        let rid = params.target_run_id.clone();
        let (thread, target_run, ws_root) = self
            .store
            .run_read(move |s| {
                let thread = s.get_thread(&tid)?;
                let run = s.get_run(&rid)?;
                if run.thread_id != thread.id {
                    return Err(legato_db::DbError::Invalid(format!(
                        "run {rid} does not belong to thread {tid}"
                    )));
                }
                let ws = s.get_workspace(&thread.workspace_id)?;
                Ok((thread, run, PathBuf::from(ws.root_path)))
            })
            .await
            .map_err(RpcError::from)?;

        match params.mode {
            RollbackMode::ForkThread => {
                let src_tid = thread.id.clone();
                let src_rid = target_run.id.clone();
                let forked = self
                    .store
                    .run_write(move |s| s.fork_thread_up_to_run(&src_tid, &src_rid, None))
                    .await
                    .map_err(RpcError::from)?;
                self.publisher
                    .emit(PushEvent::ThreadUpdated(forked.clone()));
                return Ok(ThreadRollbackResult {
                    mode: RollbackMode::ForkThread,
                    irreversible_side_effects,
                    thread_id: thread.id,
                    forked_thread_id: Some(forked.id),
                    restored_files: 0,
                    removed_files: 0,
                    invalidated_bindings: 0,
                    ledger_rev: None,
                });
            }
            RollbackMode::CodeAndChat | RollbackMode::CodeOnlyKeepMemory => {}
        }

        // Restore pre-run workspace snapshot if one exists for `target_run`.
        let (restored_files, removed_files) = if let Some(ref snap_id) = target_run.base_snapshot_id
        {
            let store_snap = self.store.clone();
            let sid = snap_id.clone();
            let res = tokio::task::spawn_blocking(move || restore_snapshot(&store_snap, &sid))
                .await
                .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))??;
            (res.restored_files, res.removed_files)
        } else {
            (0, 0)
        };

        if params.mode == RollbackMode::CodeOnlyKeepMemory {
            let lesson = format!(
                "Reverted code changes from run '{}' (prompt: {}) — avoid repeating this broken approach.",
                target_run.id,
                target_run.prompt.chars().take(100).collect::<String>()
            );
            let ledger = append_negative_lesson_to_ledger(
                self.store,
                &thread.id,
                &target_run.id,
                &lesson,
                &ws_root,
            )
            .await;
            let rev = ledger.as_ref().map(|l| l.rev);
            if let Some(l) = ledger {
                self.publisher.emit(PushEvent::ThreadLedgerUpdated(l));
            }
            return Ok(ThreadRollbackResult {
                mode: RollbackMode::CodeOnlyKeepMemory,
                irreversible_side_effects,
                thread_id: thread.id,
                forked_thread_id: None,
                restored_files,
                removed_files,
                invalidated_bindings: 0,
                ledger_rev: rev,
            });
        }

        // `CodeAndChat`: truncate messages, roll back ThreadLedger, and invalidate main native_bindings
        // updated at or after target_run so HotResume cannot resurrect undone turns (G9).
        let tid_w = thread.id.clone();
        let rid_w = target_run.id.clone();
        let cutoff_ts = target_run.created_at;
        let (keep_rev, invalidated_bindings, refreshed_thread) = self
            .store
            .run_write(move |s| {
                let keep_rev = s
                    .find_thread_ledger_rev_before_run(&tid_w, &rid_w)?
                    .unwrap_or(0);
                let _ = s.truncate_thread_ledgers_after_rev(&tid_w, keep_rev)?;
                let _ = s.delete_messages_from_run(&tid_w, &rid_w)?;
                let invalidated =
                    s.invalidate_native_bindings_after(&tid_w, keep_rev, cutoff_ts)?;
                let thr = s.get_thread(&tid_w)?;
                Ok((keep_rev, invalidated, thr))
            })
            .await
            .map_err(RpcError::from)?;

        self.publisher
            .emit(PushEvent::ThreadUpdated(refreshed_thread));
        let tid_l = thread.id.clone();
        if let Ok(Some(ledger)) = self
            .store
            .run_read(move |s| s.get_latest_thread_ledger(&tid_l))
            .await
        {
            self.publisher.emit(PushEvent::ThreadLedgerUpdated(ledger));
        }

        Ok(ThreadRollbackResult {
            mode: RollbackMode::CodeAndChat,
            irreversible_side_effects,
            thread_id: thread.id,
            forked_thread_id: None,
            restored_files,
            removed_files,
            invalidated_bindings,
            ledger_rev: Some(keep_rev),
        })
    }
}

impl ThreadService {
    /// Read-only artifact lookup exposed to `L3 capabilities/mcp/builtins.rs` (`legato_read_artifact`)
    /// so MCP Hub NEVER depends on `RunService` or `RunEngine` (strict 6-layer DAG!).
    pub async fn read_artifact_detail(&self, artifact_id: &str) -> Result<String, RpcError> {
        let aid = artifact_id.to_owned();
        self.store
            .run_read(move |s| {
                if let Ok(art) = s.get_node_artifact(&aid) {
                    return Ok(format_node_artifact_for_mcp(&art));
                }
                if let Ok(room) = s.get_discussion_room(&aid) {
                    let msgs = s.list_room_messages(&room.id).unwrap_or_default();
                    let mut out = format!(
                        "# Discussion Room `{}` ({})\nTopic: {}\nStatus: {:?}\n\n",
                        room.id, room.moderator_agent_id, room.topic, room.status
                    );
                    if let Some(pkt) = &room.decision_packet {
                        out.push_str(&format!("## Decision Summary\n{}\n\n", pkt.summary_md));
                    }
                    out.push_str("## Transcript\n");
                    for m in msgs {
                        let speaker = m.agent_id.as_deref().unwrap_or("human");
                        let refs = if m.evidence_refs.is_empty() {
                            String::new()
                        } else {
                            format!(" [{}]", m.evidence_refs.join(", "))
                        };
                        out.push_str(&format!(
                            "- #{} [{speaker}]{refs}: {}\n",
                            m.seq, m.content_md
                        ));
                    }
                    return Ok(out);
                }
                if let Ok(Some(ledger)) = s.get_latest_thread_ledger(&aid) {
                    return Ok(crate::execution::ledger::format_ledger_markdown(&ledger));
                }
                Err(legato_db::DbError::NotFound(format!("artifact {aid}")))
            })
            .await
            .map_err(RpcError::from)
    }

    pub async fn goal_set(
        &self,
        params: legato_protocol::ThreadGoalSetParams,
    ) -> Result<legato_protocol::SessionGoalConfig, RpcError> {
        if params.goal_md.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "session goal must not be empty",
            ));
        }
        let goal = self
            .store
            .run_write(move |s| s.upsert_session_goal(&params))
            .await
            .map_err(RpcError::from)?;
        self.publisher
            .emit(PushEvent::SessionGoalUpdated(goal.clone()));
        Ok(goal)
    }

    pub async fn goal_get(
        &self,
        params: legato_protocol::ThreadGoalGetParams,
    ) -> Result<legato_protocol::ThreadGoalGetResult, RpcError> {
        let tid = params.thread_id;
        let goal = self
            .store
            .run_read(move |s| s.get_session_goal(&tid))
            .await
            .map_err(RpcError::from)?;
        Ok(legato_protocol::ThreadGoalGetResult { goal })
    }

    pub async fn goal_stop(
        &self,
        params: legato_protocol::ThreadGoalStopParams,
    ) -> Result<legato_protocol::ThreadGoalStopResult, RpcError> {
        let tid = params.thread_id.clone();
        let stopped = self
            .store
            .run_write(move |s| s.stop_session_goal(&tid))
            .await
            .map_err(RpcError::from)?;
        if stopped
            && let Ok(Some(goal)) = self
                .store
                .run_read(move |s| s.get_session_goal(&params.thread_id))
                .await
        {
            self.publisher.emit(PushEvent::SessionGoalUpdated(goal));
        }
        Ok(legato_protocol::ThreadGoalStopResult { stopped })
    }
}

fn format_node_artifact_for_mcp(art: &NodeArtifact) -> String {
    let mut out = format!(
        "# Node Artifact `{}` (`{}` · attempt {})\nVerdict: {:?}\nChanged files: {}\n\n## Summary\n{}\n",
        art.id,
        art.node_key,
        art.attempt,
        art.verdict,
        art.changed_files.join(", "),
        art.summary_md
    );
    if !art.stdout_tail.trim().is_empty() {
        out.push_str(&format!(
            "\n## Stdout Tail\n```\n{}\n```\n",
            art.stdout_tail
        ));
    }
    if !art.stderr_tail.trim().is_empty() {
        out.push_str(&format!(
            "\n## Stderr Tail\n```\n{}\n```\n",
            art.stderr_tail
        ));
    }
    out
}
