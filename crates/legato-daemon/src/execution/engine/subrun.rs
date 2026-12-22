use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use chrono::Utc;
use legato_protocol::{
    ErrorCode, IsolationMode, PermissionMode, PermissionRiskTier, PushEvent, RpcError,
    RunSubrunCancelResult, RunSubrunSteerResult, SteerOutcome, SubRunDelegateMode,
    SubRunDelegateRecord, SubRunDelegateStatus,
};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use super::RunEngine;
use crate::execution::types::AdapterRunRequest;
use crate::infra::{SubRunDelegateBridge, SubRunDelegateRequest};

const MAX_SUBRUN_DEPTH: u8 = 3;
const MAX_ACTIVE_SUBRUNS_PER_PARENT: usize = 4;

#[derive(Debug, Clone)]
pub(super) struct SubRunLiveHandle {
    pub cancel_tx: watch::Sender<bool>,
    pub steer_tx: mpsc::UnboundedSender<String>,
}

impl SubRunDelegateBridge for RunEngine {
    fn spawn_delegated_subrun(
        &self,
        req: SubRunDelegateRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SubRunDelegateRecord, RpcError>> + Send + '_>> {
        Box::pin(async move { self.execute_delegated_subrun(req).await })
    }
}

impl RunEngine {
    /// Execute one bounded, monotonically permission-attenuated in-turn cross-harness sub-run
    /// invoked from `McpHub` (`legato_delegate`).
    pub async fn execute_delegated_subrun(
        &self,
        req: SubRunDelegateRequest,
    ) -> Result<SubRunDelegateRecord, RpcError> {
        let admission = self.admission().await?;
        let mut interrupt = self.inline_worker(&admission);
        drop(admission);
        let next_depth = req.parent_depth.saturating_add(1);
        if next_depth > MAX_SUBRUN_DEPTH {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("delegation depth limit ({MAX_SUBRUN_DEPTH}) exceeded"),
            ));
        }

        // Enforce per-parent concurrent sub-run limit to prevent fan-out storms.
        let active_for_parent = {
            let pid = req.parent_run_id.clone();
            self.store
                .run_read(move |s| s.list_sub_runs(Some(&pid), None))
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|r| {
                    matches!(
                        r.status,
                        SubRunDelegateStatus::Queued
                            | SubRunDelegateStatus::Running
                            | SubRunDelegateStatus::WaitingUser
                    )
                })
                .count()
        };
        if active_for_parent >= MAX_ACTIVE_SUBRUNS_PER_PARENT {
            return Err(RpcError::new(
                ErrorCode::Conflict,
                format!("parent run already has {MAX_ACTIVE_SUBRUNS_PER_PARENT} active sub-runs"),
            ));
        }

        // Monotonic permission attenuation: child NEVER exceeds parent ceiling; Review/Plan ALWAYS ReadOnly.
        let requested_perm = match req.mode {
            SubRunDelegateMode::Review | SubRunDelegateMode::Plan => PermissionMode::ReadOnly,
            SubRunDelegateMode::Delegate => {
                req.requested_permission_mode.unwrap_or(PermissionMode::Ask)
            }
        };
        let requested_tier = match req.mode {
            SubRunDelegateMode::Review | SubRunDelegateMode::Plan => PermissionRiskTier::ReadOnly,
            SubRunDelegateMode::Delegate => req
                .requested_risk_tier
                .unwrap_or_else(|| requested_perm.to_risk_tier()),
        };
        let risk_tier_ceiling = req.parent_risk_tier.attenuate(requested_tier);
        let permission_ceiling = req
            .parent_permission_mode
            .attenuate(requested_perm)
            .attenuate(risk_tier_ceiling.to_compat_permission_mode(false));
        let isolation_mode = if risk_tier_ceiling == PermissionRiskTier::ReadOnly
            || permission_ceiling == PermissionMode::ReadOnly
        {
            IsolationMode::ReadOnly
        } else {
            IsolationMode::DirectSnapshot
        };

        let adapter = self.agents.resolve(&req.agent_id)?;

        let now = Utc::now().timestamp_millis();
        let subrun_id = format!("sub_{}", Uuid::new_v4().simple());
        let mut record = SubRunDelegateRecord {
            id: subrun_id.clone(),
            parent_run_id: req.parent_run_id.clone(),
            thread_id: req.thread_id.clone(),
            agent_id: req.agent_id.clone(),
            model: req.model.clone(),
            mode: req.mode,
            prompt: req.prompt.clone(),
            depth: next_depth,
            permission_ceiling,
            risk_tier: Some(risk_tier_ceiling),
            status: SubRunDelegateStatus::Running,
            output_preview: String::new(),
            error: None,
            created_at: now,
            updated_at: now,
        };

        let rec_init = record.clone();
        self.store
            .run_write(move |s| s.upsert_sub_run(&rec_init))
            .await
            .map_err(RpcError::from)?;
        self.emit(PushEvent::SubRunUpdated(record.clone()));

        // Register independent Steer & Cancel handles so the user can steer or cancel
        // this sub-agent in the right Inspector Roster without touching the parent run!
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let (steer_tx, mut steer_rx) = mpsc::unbounded_channel::<String>();
        self.subrun_handles.lock().await.insert(
            subrun_id.clone(),
            SubRunLiveHandle {
                cancel_tx,
                steer_tx,
            },
        );

        // Attach latest ThreadLedger summary so the delegated harness inherits full context.
        let tid_for_ledger = req.thread_id.clone();
        let ledger_brief = self
            .store
            .run_read(move |s| s.get_latest_thread_ledger(&tid_for_ledger))
            .await
            .ok()
            .flatten()
            .map(|l| {
                let mut lines = vec![format!("Thread Goal: {}", l.goal_md)];
                for d in l.decisions.iter().take(6) {
                    lines.push(format!("- Decision: {} ({})", d.title, d.rationale));
                }
                for c in l.constraints.iter().take(6) {
                    lines.push(format!("- Constraint: {}", c.rule));
                }
                lines.join("\n")
            });

        let mode_label = match req.mode {
            SubRunDelegateMode::Review => "READ-ONLY CODE REVIEW",
            SubRunDelegateMode::Plan => "READ-ONLY ARCHITECTURE PLAN",
            SubRunDelegateMode::Delegate => "FOCUSED DELEGATED SUB-TASK",
        };
        let system_context = Some(format!(
            "You are running as a bounded Legato sub-agent ({mode_label}, depth {next_depth}/{MAX_SUBRUN_DEPTH}, permission ceiling: {permission_ceiling:?}).\n\
             Return a crisp, structured answer directly to the coordinating harness. Do NOT poll or ask redundant follow-ups.\n\
             {}",
            ledger_brief.unwrap_or_default()
        ));

        let subrun_native_perm = crate::infra::harness_permissions::selection_from_legacy_permission(
            &req.agent_id,
            permission_ceiling,
        );
        let adapter_req = AdapterRunRequest {
            agent_id: req.agent_id.clone(),
            model: req.model.clone(),
            reasoning_effort: None,
            cwd: req.workspace_root.clone(),
            prompt: req.prompt.clone(),
            system_context,
            resume_session_id: None,
            isolation_mode,
            role_label: format!("subrun:{mode_label}"),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: None,
            native_permission: Some(subrun_native_perm),
            disable_claude_auto_memory: false,
        };

        let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<String>();
        let store_stream = self.store.clone();
        let publisher_stream = self.publisher.clone();
        let mut live_rec = record.clone();
        let stream_task = tokio::spawn(async move {
            let mut acc = String::new();
            let mut last_emit = std::time::Instant::now();
            while let Some(chunk) = delta_rx.recv().await {
                acc.push_str(&chunk);
                if last_emit.elapsed() >= std::time::Duration::from_millis(250) {
                    live_rec.output_preview = truncate_chars(&acc, 1200);
                    live_rec.updated_at = Utc::now().timestamp_millis();
                    let snap = live_rec.clone();
                    let _ = store_stream.run_write(move |s| s.upsert_sub_run(&snap)).await;
                    publisher_stream.emit(PushEvent::SubRunUpdated(live_rec.clone()));
                    last_emit = std::time::Instant::now();
                }
            }
            acc
        });

        let mut run_fut = Box::pin(adapter.run_streaming(adapter_req, delta_tx));

        let mut steer_notes: Vec<String> = Vec::new();
        let outcome = loop {
            tokio::select! {
                _ = interrupt.wait_for(|v| *v) => break None,
                res = &mut run_fut => break Some(res),
                Some(note) = steer_rx.recv() => {
                    steer_notes.push(note);
                }
                changed = cancel_rx.changed() => {
                    if changed.is_ok() && *cancel_rx.borrow() {
                        break None;
                    }
                }
            }
        };

        // The future owns the channel sender while streaming. Close it before joining.
        drop(run_fut);
        self.subrun_handles.lock().await.remove(&subrun_id);
        let streamed_acc = stream_task.await.unwrap_or_default();

        record.updated_at = Utc::now().timestamp_millis();
        match outcome {
            None => {
                record.status = SubRunDelegateStatus::Cancelled;
                record.output_preview = truncate_chars(&streamed_acc, 4000);
                record.error = Some(
                    if *interrupt.borrow() {
                        "Daemon shutdown"
                    } else {
                        "Cancelled by user from Sub-Agent Roster"
                    }
                    .to_owned(),
                );
            }
            Some(Ok(out)) => {
                let mut text = if out.full_text.trim().is_empty() {
                    streamed_acc
                } else {
                    out.full_text
                };
                if !steer_notes.is_empty() {
                    text.push_str("\n\n[User Steer Notes Received]: ");
                    text.push_str(&steer_notes.join(" | "));
                }
                record.status = SubRunDelegateStatus::Succeeded;
                record.output_preview = truncate_chars(&text, 4000);
                record.error = None;
            }
            Some(Err(err)) => {
                record.status = SubRunDelegateStatus::Failed;
                record.output_preview = truncate_chars(&streamed_acc, 4000);
                record.error = Some(err.detail);
            }
        }

        let rec_done = record.clone();
        let _ = self
            .store
            .run_write(move |s| s.upsert_sub_run(&rec_done))
            .await;
        self.emit(PushEvent::SubRunUpdated(record.clone()));
        Ok(record)
    }

    pub async fn list_subruns(
        &self,
        parent_run_id: Option<String>,
        thread_id: Option<String>,
    ) -> Result<Vec<SubRunDelegateRecord>, RpcError> {
        self.store
            .run_read(move |s| s.list_sub_runs(parent_run_id.as_deref(), thread_id.as_deref()))
            .await
            .map_err(RpcError::from)
    }

    pub async fn steer_subrun(
        &self,
        subrun_id: &str,
        prompt: &str,
    ) -> Result<RunSubrunSteerResult, RpcError> {
        let handle = self.subrun_handles.lock().await.get(subrun_id).cloned();
        if let Some(h) = handle
            && h.steer_tx.send(prompt.trim().to_owned()).is_ok()
        {
            return Ok(RunSubrunSteerResult {
                subrun_id: subrun_id.to_owned(),
                accepted: true,
                outcome: SteerOutcome::InjectedLive,
            });
        }
        Ok(RunSubrunSteerResult {
            subrun_id: subrun_id.to_owned(),
            accepted: false,
            outcome: SteerOutcome::RunFinished,
        })
    }

    pub async fn cancel_subrun(&self, subrun_id: &str) -> Result<RunSubrunCancelResult, RpcError> {
        let handle = self.subrun_handles.lock().await.get(subrun_id).cloned();
        if let Some(h) = handle {
            let _ = h.cancel_tx.send(true);
            return Ok(RunSubrunCancelResult {
                subrun_id: subrun_id.to_owned(),
                cancelled: true,
            });
        }
        Ok(RunSubrunCancelResult {
            subrun_id: subrun_id.to_owned(),
            cancelled: false,
        })
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(max_chars).collect();
    format!("{prefix}…")
}

/// Evaluate one active `SessionGoalConfig` once a thread has been quiet for `silence_check_secs`.
pub async fn patrol_active_session_goals(
    engine: &Arc<RunEngine>,
    store: &legato_db::Store,
    publisher: &crate::infra::EventPublisher,
) {
    let Ok(goals) = store.run_read(legato_db::Store::list_active_session_goals).await else {
        return;
    };
    let now = Utc::now().timestamp_millis();
    for goal in goals {
        let tid = goal.thread_id.clone();
        let Ok(thread) = store.run_read(move |s| s.get_thread(&tid)).await else {
            continue;
        };
        if thread.active_run_id.is_some() {
            continue;
        }
        let last_activity = goal.last_checked_at.unwrap_or(thread.updated_at);
        let silence_ms = (goal.silence_check_secs as i64).saturating_mul(1000);
        if now.saturating_sub(last_activity) < silence_ms {
            continue;
        }

        // Hard caps always terminate the goal cleanly with zero further token spend.
        if goal.turns_used >= goal.max_turns || goal.tokens_used >= goal.max_tokens {
            let gid = goal.id.clone();
            if let Ok(Some(updated)) = store
                .run_write(move |s| {
                    s.update_session_goal_progress(
                        &gid,
                        legato_protocol::SessionGoalStatus::Blocked,
                        goal.turns_used,
                        goal.tokens_used,
                        Some("Reached configured max turns / token budget cap; awaiting human review."),
                    )
                })
                .await
            {
                publisher.emit(PushEvent::SessionGoalUpdated(updated));
            }
            continue;
        }

        // Fetch latest messages to judge whether goal is `done`, `blocked`, or `keep_going`.
        let tid_m = goal.thread_id.clone();
        let recent_md = store
            .run_read(move |s| s.list_messages(&tid_m))
            .await
            .unwrap_or_default()
            .into_iter()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| format!("[{:?}] {}", m.role, truncate_chars(&m.content_md, 400)))
            .collect::<Vec<_>>()
            .join("\n");

        let tid_criteria = goal.thread_id.clone();
        let criteria = store
            .run_read(move |s| s.get_latest_thread_ledger(&tid_criteria))
            .await
            .ok()
            .flatten()
            .map(|ledger| ledger.acceptance_criteria.join("\n"))
            .unwrap_or_default();
        let verdict_raw = engine
            .small_model()
            .generate(
                "Evaluate whether the session goal is satisfied. Reply with JSON {\"verdict\":\"done\"|\"blocked\"|\"keep_going\",\"reason\":\"...\"}.",
                &format!(
                    "Goal: {}\nAcceptance criteria:\n{}\n\nRecent transcript:\n{}",
                    goal.goal_md, truncate_chars(&criteria, 1600), recent_md
                ),
            )
            .await
            .unwrap_or_default();

        let (next_status, reason) = if let (Some(s), Some(e)) =
            (verdict_raw.find('{'), verdict_raw.rfind('}'))
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&verdict_raw[s..=e])
        {
            let v = val.get("verdict").and_then(serde_json::Value::as_str).unwrap_or("blocked");
            let r = val
                .get("reason")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Goal patrol check completed.")
                .to_owned();
            match v {
                "done" => (legato_protocol::SessionGoalStatus::Done, r),
                "keep_going" => (legato_protocol::SessionGoalStatus::Active, r),
                _ => (legato_protocol::SessionGoalStatus::Blocked, r),
            }
        } else {
            // Without an active SmallModel, stay Active and record patrol heartbeat cleanly.
            (
                legato_protocol::SessionGoalStatus::Active,
                "Patrol checked (awaiting next run or human verification).".to_owned(),
            )
        };

        let gid = goal.id.clone();
        let next_turns = if next_status == legato_protocol::SessionGoalStatus::Active {
            goal.turns_used.saturating_add(1)
        } else {
            goal.turns_used
        };
        if let Ok(Some(updated)) = store
            .run_write(move |s| {
                s.update_session_goal_progress(
                    &gid,
                    next_status,
                    next_turns,
                    goal.tokens_used,
                    Some(&reason),
                )
            })
            .await
        {
            publisher.emit(PushEvent::SessionGoalUpdated(updated));
        }
    }
}
