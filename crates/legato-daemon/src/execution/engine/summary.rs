use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use legato_db::NewAttentionItem;
use legato_protocol::{
    AgentBinding, AttentionKind, AttentionOption, AttentionSummary, AttentionSummaryOutcome,
    AttentionSummaryState, ExecutionSlot, IsolationMode, NodeKind, NodeStatus, RpcError, Run,
};
use tokio::sync::mpsc;

use super::RunEngine;
use crate::execution::routing::{current_slot_for_run, format_slot_label};
use crate::execution::types::AdapterRunRequest;
use crate::infra::orchestration_store::execution_slot_key;

pub(super) struct TerminalActivityInput<'a> {
    pub run: &'a Run,
    pub kind: AttentionKind,
    pub primary_agent: Option<String>,
    pub primary_binding: Option<AgentBinding>,
    pub cwd: &'a Path,
    pub output_text: String,
    pub changed_files: Vec<String>,
    pub error_detail: Option<String>,
}

struct HiddenSummaryInput {
    item_id: String,
    primary_slot: ExecutionSlot,
    cwd: PathBuf,
    original_input: String,
    final_output: String,
    changed_files: Vec<String>,
    error_detail: Option<String>,
    run_failed: bool,
}

impl RunEngine {
    pub(super) fn raise_compare_candidate_pick(&self, run: &Run) {
        let Ok(nodes) = self.store.list_run_nodes_for_run(&run.id) else {
            return;
        };
        let succeeded: Vec<_> = nodes
            .into_iter()
            .filter(|n| n.kind == NodeKind::Agent && n.status == NodeStatus::Succeeded)
            .collect();
        if succeeded.len() < 2 {
            return;
        }
        let patches = self.store.list_patches_for_run(&run.id).unwrap_or_default();
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        let options: Vec<AttentionOption> = succeeded
            .iter()
            .map(|n| {
                let patch = patches
                    .iter()
                    .find(|p| p.node_id.as_deref() == Some(n.id.as_str()));
                let desc = patch
                    .map(|p| p.summary.clone())
                    .unwrap_or_else(|| n.output_md.chars().take(120).collect());
                AttentionOption {
                    id: n.id.clone(),
                    label: n.label.clone(),
                    description: Some(desc),
                    action: Some("choose_candidate".to_owned()),
                    high_impact: true,
                }
            })
            .collect();
        let evidence = serde_json::json!({
            "kind": "candidate_pick",
            "candidates": succeeded.iter().map(|n| {
                let patch = patches.iter().find(|p| p.node_id.as_deref() == Some(n.id.as_str()));
                serde_json::json!({
                    "node_id": n.id,
                    "label": n.label,
                    "agent_id": n.agent_id,
                    "model": n.model,
                    "patch_id": patch.map(|p| p.id.clone()),
                    "files_changed": patch.map(|p| p.files_changed.len()).unwrap_or(0),
                    "excerpt": n.output_md.chars().take(400).collect::<String>(),
                })
            }).collect::<Vec<_>>()
        });
        let _ = self.attention.raise(NewAttentionItem {
            kind: AttentionKind::CandidatePick,
            workspace_id: ws_id,
            workspace_name: ws_name,
            thread_id: run.thread_id.clone(),
            thread_title: thr_title,
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: run.primary_agent_id.clone(),
            slot_key: None,
            slot_label: None,
            group_key: Some(run.id.clone()),
            title: format!("选择对比方案（{} 份候选）", succeeded.len()),
            question: "多模型对比已完成，请查看各方案证据后选择要采纳的候选结果。".to_owned(),
            consequence: "采纳后可将该候选补丁应用到工作区；不预选任何高影响方案。".to_owned(),
            evidence_json: evidence.to_string(),
            options,
            original_input: run.prompt.clone(),
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: Some(run.id.clone()),
        });
    }

    pub(super) fn raise_terminal_activity_and_summarize(
        self: &Arc<Self>,
        input: TerminalActivityInput<'_>,
    ) {
        let TerminalActivityInput {
            run,
            kind,
            primary_agent,
            primary_binding,
            cwd,
            output_text,
            changed_files,
            error_detail,
        } = input;
        let (ws_id, ws_name, thr_title) = self.thread_context_meta(&run.thread_id);
        let agent_id = primary_agent.unwrap_or_else(|| "legato-demo".to_owned());
        let slot = current_slot_for_run(&self.agents, &agent_id, primary_binding.as_ref(), None);
        let slot_label = slot.label.clone();
        let slot_key = execution_slot_key(&slot);

        let title = match kind {
            AttentionKind::RunFailed => format!("运行失败 · {thr_title}"),
            _ => format!("运行已完成 · {thr_title}"),
        };
        let evidence = serde_json::json!({
            "changed_files": changed_files,
            "error_detail": error_detail,
            "shape": run.shape,
        });

        let Ok(item) = self.attention.raise(NewAttentionItem {
            kind,
            workspace_id: ws_id,
            workspace_name: ws_name,
            thread_id: run.thread_id.clone(),
            thread_title: thr_title,
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: Some(agent_id),
            slot_key: Some(slot_key),
            slot_label,
            group_key: Some(run.id.clone()),
            title,
            question: String::new(),
            consequence: String::new(),
            evidence_json: evidence.to_string(),
            options: Vec::new(),
            original_input: run.prompt.clone(),
            summary: None,
            summary_state: AttentionSummaryState::Summarizing,
            resolver_ref: None,
        }) else {
            return;
        };

        // Attach real duration and tool/file activity telemetry for the 5-Gate anti-interruption stack.
        let run_duration_ms = run
            .started_at
            .map(|start| {
                let end = run
                    .finished_at
                    .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
                u64::try_from(end.saturating_sub(start)).unwrap_or(0)
            });
        let tool_calls_count = u32::try_from(changed_files.len()).unwrap_or(0);
        let axis_state = if kind == AttentionKind::RunFailed {
            let lower_err = error_detail
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();
            if lower_err.contains("rate limit")
                || lower_err.contains("quota")
                || lower_err.contains("429")
            {
                Some(legato_protocol::AttentionAxisState::LimitReached)
            } else {
                Some(legato_protocol::AttentionAxisState::Unknown)
            }
        } else {
            Some(legato_protocol::AttentionAxisState::AwaitingReview)
        };
        if let Ok(enriched) = self.store.update_attention_telemetry(
            &item.id,
            axis_state,
            run_duration_ms,
            Some(tool_calls_count),
        ) {
            self.emit(legato_protocol::PushEvent::AttentionChanged(enriched));
        }

        let engine = Arc::clone(self);
        let cwd_buf = cwd.to_path_buf();
        let prompt_orig = run.prompt.clone();
        let item_id = item.id.clone();
        let failed = kind == AttentionKind::RunFailed;
        tokio::spawn(async move {
            engine
                .run_hidden_model_summary(HiddenSummaryInput {
                    item_id,
                    primary_slot: slot,
                    cwd: cwd_buf,
                    original_input: prompt_orig,
                    final_output: output_text,
                    changed_files,
                    error_detail,
                    run_failed: failed,
                })
                .await;
        });
    }

    /// Retry model summary generation for a completed/failed activity item (`attention.retry_summary`).
    pub async fn retry_item_summary(
        self: &Arc<Self>,
        item_id: &str,
    ) -> Result<legato_protocol::AttentionItem, RpcError> {
        let item = self.attention.get(item_id)?;
        let updated = self.attention.update_summary(
            item_id,
            AttentionSummaryState::Summarizing,
            None,
            None,
        )?;
        let rid = item.run_id.clone();
        let wid = item.workspace_id.clone();
        let (run, cwd) = self
            .store
            .run_read(move |s| {
                let run = rid.as_deref().and_then(|r| s.get_run(r).ok());
                let cwd = s
                    .get_workspace(&wid)
                    .map(|w| PathBuf::from(w.root_path))
                    .unwrap_or_else(|_| PathBuf::from("."));
                Ok((run, cwd))
            })
            .await
            .unwrap_or_else(|_| (None, PathBuf::from(".")));
        let agent_id = item
            .agent_id
            .clone()
            .or_else(|| run.as_ref().and_then(|r| r.primary_agent_id.clone()))
            .unwrap_or_else(|| "legato-demo".to_owned());
        let slot = current_slot_for_run(&self.agents, &agent_id, None, None);
        let output_text = run
            .as_ref()
            .and_then(|r| r.summary_md.clone())
            .unwrap_or_default();
        let error_detail = run.as_ref().and_then(|r| r.error_detail.clone());
        let changed_files: Vec<String> =
            serde_json::from_str::<serde_json::Value>(&item.evidence_json)
                .ok()
                .and_then(|v| {
                    v.get("changed_files")
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(str::to_owned))
                                .collect()
                        })
                })
                .unwrap_or_default();
        let failed = item.kind == AttentionKind::RunFailed;
        let orig_input = item.original_input.clone();
        let engine = Arc::clone(self);
        let id_owned = item_id.to_owned();
        tokio::spawn(async move {
            engine
                .run_hidden_model_summary(HiddenSummaryInput {
                    item_id: id_owned,
                    primary_slot: slot,
                    cwd,
                    original_input: orig_input,
                    final_output: output_text,
                    changed_files,
                    error_detail,
                    run_failed: failed,
                })
                .await;
        });
        Ok(updated)
    }

    /// Generate a structured JSON completion summary (`headline`, `summary`, `outcome`, `next_steps`)
    /// using the session's OWN Harness & ExecutionSlot in a hidden, strictly read-only, zero-pollution
    /// call. Retries along the configured failover chain if the primary slot fails.
    ///
    /// STRICT INVARIANT: NEVER falls back to rule-based text concatenation; if every candidate slot
    /// fails or returns invalid JSON, sets `summary_state = Failed` with explicit retry support.
    async fn run_hidden_model_summary(&self, input: HiddenSummaryInput) {
        let HiddenSummaryInput {
            item_id,
            primary_slot,
            cwd,
            original_input,
            final_output,
            changed_files,
            error_detail,
            run_failed,
        } = input;
        let item_id = item_id.as_str();
        let cwd = cwd.as_path();
        let error_detail = error_detail.as_deref();
        let mut slots_to_try = vec![primary_slot];
        if let Some(orch) = self.agents.orchestration() {
            let chain = orch.get_auto_routing().failover_chain;
            for cand in chain.into_iter().filter(|s| s.enabled) {
                let key = execution_slot_key(&cand);
                if !slots_to_try.iter().any(|s| execution_slot_key(s) == key) {
                    slots_to_try.push(cand);
                }
            }
        }

        let output_excerpt: String = final_output.chars().take(4_000).collect();
        let files_line = if changed_files.is_empty() {
            "None".to_owned()
        } else {
            changed_files.join(", ")
        };
        let err_line = error_detail.unwrap_or("None");
        let status_hint = if run_failed { "failed" } else { "succeeded" };
        let summary_prompt = format!(
            "You are generating a concise inbox completion notification summary for a completed Legato agent run.\n\
             Return ONLY a valid JSON object (no markdown fences, no prose outside JSON) with exact keys:\n\
             {{\"headline\": string, \"summary\": string, \"outcome\": \"succeeded\"|\"partial\"|\"failed\", \"next_steps\": string[]}}\n\n\
             Run status: {status_hint}\n\
             Original user input:\n{original_input}\n\n\
             Changed files: {files_line}\n\
             Error detail: {err_line}\n\n\
             Final output excerpt:\n{output_excerpt}\n"
        );

        let summary_sys_instruction = "Respond strictly with one JSON object: {\"headline\":\"...\",\"summary\":\"...\",\"outcome\":\"succeeded|partial|failed\",\"next_steps\":[]}. Do not call any tools or edit any files.";

        // Fast path (W1-1): use Legato's L0 `SmallModel` directly over HTTP (0ms CLI fork overhead)
        // when live CLIs are enabled and a SmallModel provider is available; falls back seamlessly
        // to the session's Harness slot failover chain if SmallModel is unavailable or fails.
        // STRICT INVARIANT: NEVER synthesize a rule-based fallback summary.
        if !self.uses_mock_only_agents()
            && let Ok(Ok(val)) = tokio::time::timeout(
                Duration::from_secs(15),
                self.small_model
                    .generate_json::<serde_json::Value>(summary_sys_instruction, &summary_prompt),
            )
            .await
            && let Ok(mut parsed) = parse_model_summary_json(&val.to_string())
        {
            parsed.generated_by_agent = Some("small_model".to_owned());
            parsed.generated_by_slot = Some("SmallModel (Fast)".to_owned());
            let _ = self.attention.update_summary(
                item_id,
                AttentionSummaryState::Ready,
                Some(&parsed),
                None,
            );
            return;
        }

        let mut last_err = "no available slot for summary generation".to_owned();
        for slot in slots_to_try {
            let Ok(adapter) = self
                .agents
                .resolve_for_binding(&slot.agent_id, Some(&slot.binding))
            else {
                last_err = format!("slot `{}` unavailable", slot.agent_id);
                continue;
            };
            let (tx, _rx) = mpsc::unbounded_channel();
            // Strictly read-only, fresh, zero-pollution hidden run:
            // - does NOT touch native_bindings
            // - does NOT append messages or change last_assistant_agent
            // - does NOT create patches
            // - does NOT record slot failover cooldowns
            let req = AdapterRunRequest {
                agent_id: slot.agent_id.clone(),
                model: slot.model.clone(),
                reasoning_effort: Some("low".to_owned()),
                prompt: summary_prompt.clone(),
                system_context: Some(summary_sys_instruction.to_owned()),
                resume_session_id: None,
                isolation_mode: IsolationMode::ReadOnly,
                cwd: cwd.to_path_buf(),
                role_label: "LegatoHiddenSummary".to_owned(),
                binding_override: Some(slot.binding.clone()),
                attention_ctx: None,
                mcp_injection: None,
                native_permission: None,
                disable_claude_auto_memory: false,
            };
            match tokio::time::timeout(Duration::from_secs(45), adapter.run_streaming(req, tx))
                .await
            {
                Ok(Ok(out)) => match parse_model_summary_json(&out.full_text) {
                    Ok(mut parsed) => {
                        parsed.generated_by_agent = Some(slot.agent_id.clone());
                        parsed.generated_by_slot = slot.label.clone().or_else(|| {
                            Some(format_slot_label(
                                &self.agents,
                                &slot.agent_id,
                                &slot.binding,
                            ))
                        });
                        let _ = self.attention.update_summary(
                            item_id,
                            AttentionSummaryState::Ready,
                            Some(&parsed),
                            None,
                        );
                        return;
                    }
                    Err(parse_err) => {
                        last_err = format!(
                            "model `{}` returned invalid summary JSON: {parse_err}",
                            slot.agent_id
                        );
                    }
                },
                Ok(Err(rpc_err)) => {
                    last_err = format!("slot `{}` failed: {}", slot.agent_id, rpc_err.detail);
                }
                Err(_) => {
                    last_err = format!("slot `{}` timed out generating summary", slot.agent_id);
                }
            }
        }

        // Strict policy: NEVER synthesize a fallback summary by rule concatenation!
        let _ = self.attention.update_summary(
            item_id,
            AttentionSummaryState::Failed,
            None,
            Some(&last_err),
        );
    }
}

pub(super) fn parse_slot_binding_from_key(slot_key: Option<&str>) -> Option<AgentBinding> {
    let key = slot_key?;
    if key.ends_with("::native_official") {
        return Some(AgentBinding::NativeOfficial);
    }
    if let Some((_, target_id)) = key.split_once("::gateway::")
        && !target_id.is_empty()
    {
        return Some(AgentBinding::LegatoGateway {
            target_id: target_id.to_owned(),
            default_model: None,
        });
    }
    None
}

/// Parse strict structured summary JSON returned by the model (stripping optional code fences).
pub fn parse_model_summary_json(raw: &str) -> Result<AttentionSummary, String> {
    let trimmed = raw.trim();
    let candidate = if let Some(start) = trimmed.find('{')
        && let Some(end) = trimmed.rfind('}')
        && end > start
    {
        &trimmed[start..=end]
    } else {
        trimmed
    };
    let val: serde_json::Value = serde_json::from_str(candidate).map_err(|e| e.to_string())?;
    let headline = val
        .get("headline")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'headline'".to_owned())?
        .to_owned();
    let summary = val
        .get("summary")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'summary'".to_owned())?
        .to_owned();
    let outcome = match val.get("outcome").and_then(serde_json::Value::as_str) {
        Some("succeeded") => AttentionSummaryOutcome::Succeeded,
        Some("partial") => AttentionSummaryOutcome::Partial,
        Some("failed") => AttentionSummaryOutcome::Failed,
        other => return Err(format!("invalid or missing 'outcome': {other:?}")),
    };
    let next_steps = val
        .get("next_steps")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(AttentionSummary {
        headline,
        summary,
        outcome,
        next_steps,
        generated_by_agent: None,
        generated_by_slot: None,
    })
}
