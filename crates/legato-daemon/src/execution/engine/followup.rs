use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{
    AgentBinding, AttentionAskMode, AttentionAskParams, AttentionAskResult, AttentionAskStatus,
    ExecutionSlot, IsolationMode, MessageRole, PushEvent, RpcError,
};
use tokio::sync::mpsc;

use super::RunEngine;
use super::summary::parse_slot_binding_from_key;
use crate::execution::routing::current_slot_for_run;
use crate::execution::types::AdapterRunRequest;
use crate::infra::orchestration_store::execution_slot_key;

impl RunEngine {
    pub async fn ask_followup(
        self: &Arc<Self>,
        params: AttentionAskParams,
    ) -> Result<AttentionAskResult, RpcError> {
        let item = self.attention.get(&params.item_id)?;
        let agent_id = if let Some(aid) = item.agent_id.clone() {
            aid
        } else if let Some(rid) = item.run_id.clone() {
            self.store
                .run_read(move |s| s.get_run(&rid))
                .await
                .ok()
                .and_then(|r| r.primary_agent_id)
                .unwrap_or_else(|| "legato-demo".to_owned())
        } else {
            "legato-demo".to_owned()
        };

        let binding = parse_slot_binding_from_key(item.slot_key.as_deref()).unwrap_or_else(|| {
            self.agents
                .orchestration()
                .map(|o| o.binding_for_agent(&agent_id))
                .unwrap_or(AgentBinding::NativeOfficial)
        });
        let slot = current_slot_for_run(&self.agents, &agent_id, Some(&binding), None);
        let slot_key = execution_slot_key(&slot);

        let cooling = self
            .agents
            .orchestration()
            .is_some_and(|o| o.slot_cooldowns.is_cooling_down(&slot_key));
        let can_bypass = !cooling
            && self.agents.is_slot_ready(&agent_id, &binding)
            && self
                .agents
                .resolve_for_binding(&agent_id, Some(&binding))
                .is_ok_and(|a| a.supports_read_only_bypass());

        let mode = if can_bypass {
            AttentionAskMode::Bypass
        } else {
            AttentionAskMode::Queued
        };

        let (result, created_new) =
            self.attention
                .record_ask(&params, Some(&agent_id), Some(&slot_key), mode)?;
        if !created_new {
            return Ok(result);
        }

        // Mirror the user's follow-up question into the original thread with a `followup_question` tag.
        let tid = item.thread_id.clone();
        let rid = item.run_id.clone();
        let nid = item.node_id.clone();
        let q_text = params.question.clone();
        if let Ok(q_msg) = self
            .store
            .run_write(move |s| {
                s.append_tagged_message(
                    &tid,
                    rid.as_deref(),
                    nid.as_deref(),
                    MessageRole::User,
                    None,
                    &q_text,
                    Some("followup_question"),
                )
            })
            .await
        {
            self.emit(PushEvent::MessageCreated(q_msg));
        }

        if mode == AttentionAskMode::Bypass
            && let Some(ask_msg) = result.message.clone()
        {
            let engine = Arc::clone(self);
            tokio::spawn(async move {
                engine.execute_bypass_ask_task(item, ask_msg, slot).await;
            });
        }

        Ok(result)
    }

    async fn execute_bypass_ask_task(
        &self,
        item: legato_protocol::AttentionItem,
        ask_msg: legato_protocol::AttentionMessage,
        slot: ExecutionSlot,
    ) {
        let cwd = self
            .store
            .get_workspace(&item.workspace_id)
            .map(|w| PathBuf::from(w.root_path))
            .unwrap_or_else(|_| PathBuf::from("."));

        // Gather compact recent thread context + pending request question & evidence (read-only).
        let recent_turns = self
            .store
            .list_messages(&item.thread_id)
            .unwrap_or_default()
            .into_iter()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| {
                let who = m.agent_id.as_deref().unwrap_or(match m.role {
                    MessageRole::User => "User",
                    MessageRole::Assistant => "Assistant",
                    MessageRole::System => "System",
                    MessageRole::Tool => "Tool",
                });
                let snippet: String = m.content_md.chars().take(400).collect();
                format!("[{who}]: {snippet}")
            })
            .collect::<Vec<_>>()
            .join("\n");

        let bypass_prompt = format!(
            "The user is asking a clarifying follow-up question about a pending approval/question request in their Inbox.\n\
             Answer concisely and accurately based ONLY on read-only inspection and the request context below. Do NOT edit files or execute destructive commands.\n\n\
             ## Pending Request\n\
             - Title: {}\n\
             - Question: {}\n\
             - Consequence: {}\n\
             - Evidence: {}\n\n\
             ## Recent Thread Context\n\
             {}\n\n\
             ## User Follow-Up Question\n\
             {}\n",
            item.title,
            item.question,
            item.consequence,
            item.evidence_json,
            recent_turns,
            ask_msg.question
        );

        let bypass_run_id = format!("bypass_{}", uuid::Uuid::new_v4().simple());
        let Ok(adapter) = self
            .agents
            .resolve_for_binding(&slot.agent_id, Some(&slot.binding))
        else {
            let _ = self.attention.finish_ask(
                &ask_msg.id,
                AttentionAskStatus::Failed,
                Some("目标执行者当前不可用"),
                Some(&bypass_run_id),
            );
            return;
        };

        let (tx, _rx) = mpsc::unbounded_channel();
        // Strictly read-only, zero-pollution bypass request:
        // NEVER touches native_bindings, NEVER updates last_assistant_agent,
        // NEVER creates patches, NEVER records failover cooldowns.
        let req = AdapterRunRequest {
            agent_id: slot.agent_id.clone(),
            model: slot.model.clone(),
            reasoning_effort: None,
            prompt: bypass_prompt,
            system_context: Some(
                "You are answering a read-only follow-up question from Legato's Inbox. Do not modify files or run mutating commands."
                    .to_owned(),
            ),
            resume_session_id: None,
            isolation_mode: IsolationMode::ReadOnly,
            cwd,
            role_label: "LegatoBypassAsk".to_owned(),
            binding_override: Some(slot.binding.clone()),
            attention_ctx: None,
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };

        match tokio::time::timeout(Duration::from_secs(60), adapter.run_streaming(req, tx)).await {
            Ok(Ok(out)) => {
                let answer = out.full_text.trim().to_owned();
                let tid = item.thread_id.clone();
                let rid = item.run_id.clone();
                let nid = item.node_id.clone();
                let aid = slot.agent_id.clone();
                let ans_for_db = answer.clone();
                if let Ok(a_msg) = self
                    .store
                    .run_write(move |s| {
                        s.append_tagged_message(
                            &tid,
                            rid.as_deref(),
                            nid.as_deref(),
                            MessageRole::Assistant,
                            Some(&aid),
                            &ans_for_db,
                            Some("followup_answer"),
                        )
                    })
                    .await
                {
                    self.emit(PushEvent::MessageCreated(a_msg));
                }
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Answered,
                    Some(&answer),
                    Some(&bypass_run_id),
                );
            }
            Ok(Err(err)) => {
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Failed,
                    Some(&format!("旁路回答失败：{}", err.detail)),
                    Some(&bypass_run_id),
                );
            }
            Err(_) => {
                let _ = self.attention.finish_ask(
                    &ask_msg.id,
                    AttentionAskStatus::Failed,
                    Some("旁路回答超时"),
                    Some(&bypass_run_id),
                );
            }
        }
    }

    /// Execute any queued follow-up asks for `thread_id` once the primary session is no longer suspended.
    pub async fn drain_queued_asks_for_thread(&self, thread_id: &str) {
        let tid = thread_id.to_owned();
        let Ok(queued) = self
            .store
            .run_read(move |s| s.list_queued_asks_for_thread(&tid))
            .await
        else {
            return;
        };
        for ask_msg in queued {
            let Ok(item) = self.attention.get(&ask_msg.item_id) else {
                continue;
            };
            let agent_id = ask_msg
                .responder_agent_id
                .clone()
                .or_else(|| item.agent_id.clone())
                .unwrap_or_else(|| "legato-demo".to_owned());
            let binding = parse_slot_binding_from_key(
                ask_msg
                    .responder_slot_key
                    .as_deref()
                    .or(item.slot_key.as_deref()),
            )
            .unwrap_or(AgentBinding::NativeOfficial);
            let slot = current_slot_for_run(&self.agents, &agent_id, Some(&binding), None);
            self.execute_bypass_ask_task(item, ask_msg, slot).await;
        }
    }
}
