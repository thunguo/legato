use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use legato_gateway::GatewayRuntime;
use legato_protocol::{
    AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, ErrorCode, ModelInfo, RpcError,
};
use tokio::sync::mpsc;

use super::subprocess::execute_cli_subprocess;
use crate::execution::protocol::run_bidirectional;
use crate::execution::types::{
    AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture, CliDialect,
};
use crate::infra::OrchestrationStore;

#[derive(Debug, Clone)]
pub struct LocalStreamingAdapter {
    info: AgentInfo,
    chunk_delay: Duration,
}

impl LocalStreamingAdapter {
    #[must_use]
    pub fn studio_demo(chunk_delay: Duration) -> Self {
        Self {
            info: AgentInfo {
                id: "legato-demo".to_owned(),
                display_name: "Legato Studio Demo".to_owned(),
                binary_name: "built-in".to_owned(),
                availability: AgentAvailability::Mock,
                version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                auth_source: Some("built_in".to_owned()),
                default_model: Some("studio-v2-preview".to_owned()),
                models: vec!["studio-v2-preview".to_owned()],
                model_catalog: vec![ModelInfo {
                    id: "studio-v2-preview".to_owned(),
                    display_name: "Studio v2 Preview".to_owned(),
                    is_default: true,
                    reasoning_efforts: vec!["medium".to_owned()],
                    default_effort: Some("medium".to_owned()),
                    release_date: None,
                }],
                reasoning_efforts: vec!["medium".to_owned()],
                auth_methods: Vec::new(),
                active_binding: Some(AgentBinding::NativeOfficial),
                capabilities: AgentCapabilities {
                    streaming: true,
                    native_session_resume: true,
                    tool_permissions: true,
                    structured_diff: true,
                    vision: false,
                    cost_reporting: true,
                    live_steer: true,
                    mid_session_mode_switch: true,
                    inline_approval_note: true,
                    strict_mcp_isolation: true,
                    mcp_list_changed: true,
                    permission_limitation_note: None,
                },
                permission_schema: crate::infra::harness_permissions::permission_schema_for_harness(
                    "legato-demo",
                    None,
                    None,
                ),
                install_hint: None,
                login_hint: None,
                diagnostics: None,
            },
            chunk_delay,
        }
    }

    #[must_use]
    pub(super) fn from_info(info: AgentInfo, chunk_delay: Duration) -> Self {
        Self { info, chunk_delay }
    }
}

impl AgentAdapter for LocalStreamingAdapter {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn info(&self) -> AgentInfo {
        self.info.clone()
    }

    fn run_streaming(
        &self,
        req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
        let display_name = self.info.display_name.clone();
        let agent_id = self.info.id.clone();
        let model = req
            .model
            .clone()
            .or_else(|| self.info.default_model.clone())
            .unwrap_or_else(|| "default".to_owned());
        let delay = self.chunk_delay;

        Box::pin(async move {
            // Structured JSON summary response when invoked as a model for hidden completion summaries.
            if req.role_label == "LegatoHiddenSummary" {
                let is_failed = req.prompt.contains("Run status: failed");
                let outcome = if is_failed { "failed" } else { "succeeded" };
                let headline = if is_failed {
                    format!("{display_name} 运行失败")
                } else {
                    format!("{display_name} 已完成任务")
                };
                let summary_json = serde_json::json!({
                    "headline": headline,
                    "summary": format!("{display_name} (`{model}`) 已在 `{}` 完成本次执行，可在原会话查看完整结果。", req.cwd.display()),
                    "outcome": outcome,
                    "next_steps": if is_failed { vec!["查看错误详情并重试"] } else { vec!["检查改动或继续下一轮对话"] }
                })
                .to_string();
                let _ = chunks.send(summary_json.clone());
                return Ok(AdapterRunOutput {
                    full_text: summary_json,
                    native_session_id: None,
                    tokens_in: 32,
                    tokens_out: 48,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            if req.role_label == "DiscussionStance" {
                // Ground stance in a real workspace file if one exists so evidence anchor validation passes!
                let sample_ref = first_workspace_file_anchor(&req.cwd);
                let stance = serde_json::json!({
                    "position": format!("{display_name} recommends keeping locking boundaries minimal and explicit."),
                    "key_concern": format!("Avoid blocking async tasks across shared state ({agent_id} perspective)."),
                    "evidence_refs": sample_ref.into_iter().collect::<Vec<_>>(),
                })
                .to_string();
                let _ = chunks.send(stance.clone());
                return Ok(AdapterRunOutput {
                    full_text: stance,
                    native_session_id: Some(format!("room_sess_{agent_id}")),
                    tokens_in: 36,
                    tokens_out: 44,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            if req.role_label == "DiscussionConflictGate" {
                // Deterministic conflict gate: interject ONLY when seeing a new initial claim or human constraint
                // for the first time; return silent `pass` once rebuttal/consensus exists (zero fluff!).
                let has_rebuttal = req.prompt.contains("Rebuttal")
                    || req.prompt.contains("verified")
                    || req.prompt.contains("counter-point")
                    || req.prompt.contains("Disputed")
                    || req.prompt.contains("[codex]:");
                let has_human_preempt = req.prompt.contains("[human]:");
                let should_interject =
                    has_human_preempt || (!has_rebuttal && agent_id == "codex");
                let vote = if should_interject {
                    serde_json::json!({
                        "action": "interject",
                        "urgency": 3,
                        "conflict_type": "code_fact",
                        "summary": if has_human_preempt {
                            "Addressing newly injected human constraint with concrete file evidence"
                        } else {
                            "Potential concurrency/edge-case mismatch in current proposal"
                        }
                    })
                } else {
                    serde_json::json!({
                        "action": "pass",
                        "urgency": 1,
                        "conflict_type": "edge_case",
                        "summary": "No material contradiction; aligned with verified evidence"
                    })
                }
                .to_string();
                let _ = chunks.send(vote.clone());
                return Ok(AdapterRunOutput {
                    full_text: vote,
                    native_session_id: Some(format!("room_sess_{agent_id}")),
                    tokens_in: 24,
                    tokens_out: 28,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            if req.role_label == "DiscussionRebuttal" {
                let anchor_str = first_workspace_file_anchor(&req.cwd)
                    .map(|r| format!(" Verified at `{r}`."))
                    .unwrap_or_default();
                let rebuttal = format!(
                    "Rebuttal ({display_name}): checked repository code directly.{anchor_str} Recommend isolating shared state mutations behind explicit non-blocking boundaries."
                );
                let _ = chunks.send(rebuttal.clone());
                return Ok(AdapterRunOutput {
                    full_text: rebuttal,
                    native_session_id: Some(format!("room_sess_{agent_id}")),
                    tokens_in: 42,
                    tokens_out: 56,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            if req.role_label == "LegatoBypassAsk" {
                let answer = format!(
                    "（{display_name} 只读旁路回答）已检查当前请求上下文：可安全回滚并在确认后继续执行。"
                );
                let _ = chunks.send(answer.clone());
                return Ok(AdapterRunOutput {
                    full_text: answer,
                    native_session_id: None,
                    tokens_in: 24,
                    tokens_out: 28,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                });
            }

            let session_id = req
                .resume_session_id
                .clone()
                .unwrap_or_else(|| format!("demo_sess_{agent_id}_{}", uuid::Uuid::new_v4()));
            // Emit structured RunActivity events so UI activity timelines activate cleanly even in demo/mock mode.
            if let Some(ref att) = req.attention_ctx {
                att.checkpoint_native_session(&req.cwd, &session_id).await?;
                crate::execution::protocol::emit_activity(
                    att,
                    legato_protocol::RunActivityKind::ThinkingDelta,
                    "Analyzing workspace",
                    Some(format!("Inspecting `{}`", req.cwd.display())),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                );
                crate::execution::protocol::emit_activity(
                    att,
                    legato_protocol::RunActivityKind::ToolStarted,
                    "Read",
                    None,
                    Some(req.cwd.display().to_string()),
                    None,
                    Some("running".to_owned()),
                    None,
                    None,
                    None,
                );
            }

            let prompt_preview: String = req.prompt.chars().take(120).collect();
            let mode_note = if let Some(sid) = &req.resume_session_id {
                format!("Hot-resumed native session `{sid}`.")
            } else if req.system_context.is_some() {
                "Received structured Live Context Spine handoff packet.".to_owned()
            } else {
                "Fresh session.".to_owned()
            };

            let mut segments = vec![
                format!("### {display_name} (`{model}`)\n\n"),
                format!("**Role**: {} · {mode_note}\n\n", req.role_label),
                format!(
                    "Analyzed request in `{}`: {}\n\n",
                    req.cwd.display(),
                    prompt_preview
                ),
                "- Verified context boundaries and scoped changes.\n".to_owned(),
                "- Ready for inspection, comparison, or patch verification.\n".to_owned(),
            ];

            let mut full_text = String::new();
            for segment in segments.drain(..) {
                if !delay.is_zero() {
                    if let Some(ref att) = req.attention_ctx {
                        let mut cancel = att.cancel_rx.clone();
                        tokio::select! {
                            _ = crate::execution::protocol::wait_for_cancel(&mut cancel) => {
                                return Err(RpcError::new(ErrorCode::Conflict, "run cancelled"));
                            }
                            _ = tokio::time::sleep(delay) => {}
                        }
                    } else {
                        tokio::time::sleep(delay).await;
                    }
                }
                if let Some(ref att) = req.attention_ctx
                    && let Some(ref rx_arc) = att.steer_rx
                    && let Ok(mut guard) = rx_arc.try_lock()
                {
                    while let Ok(steer) = guard.try_recv() {
                        let note = format!("\n> [Steered] Adjusted focus: {steer}\n");
                        full_text.push_str(&note);
                        let _ = chunks.send(note);
                    }
                }
                full_text.push_str(&segment);
                let _ = chunks.send(segment);
            }

            if let Some(ref att) = req.attention_ctx {
                crate::execution::protocol::emit_activity(
                    att,
                    legato_protocol::RunActivityKind::ToolFinished,
                    "Read",
                    None,
                    Some(req.cwd.display().to_string()),
                    None,
                    Some("ok".to_owned()),
                    Some(12),
                    None,
                    None,
                );
            }

            let tokens_in = i64::try_from(req.prompt.len() / 4 + 16).unwrap_or(16);
            let tokens_out = i64::try_from(full_text.len() / 4 + 8).unwrap_or(32);

            Ok(AdapterRunOutput {
                full_text,
                native_session_id: Some(session_id),
                tokens_in,
                tokens_out,
                stderr_diagnostics: None,
                discovered_acp_modes: None,
            })
        })
    }
}

/// Real subprocess streaming CLI adapter supporting Claude Code, Codex CLI, and ACP CLIs.
#[derive(Debug, Clone)]
pub struct CliStreamingAdapter {
    info: AgentInfo,
    dialect: CliDialect,
    binary_path: PathBuf,
    gateway: Option<Arc<GatewayRuntime>>,
    orchestration: Option<Arc<OrchestrationStore>>,
}

impl CliStreamingAdapter {
    #[must_use]
    pub fn new(
        info: AgentInfo,
        dialect: CliDialect,
        binary_path: PathBuf,
        gateway: Option<Arc<GatewayRuntime>>,
        orchestration: Option<Arc<OrchestrationStore>>,
    ) -> Self {
        Self {
            info,
            dialect,
            binary_path,
            gateway,
            orchestration,
        }
    }
}

impl AgentAdapter for CliStreamingAdapter {
    fn id(&self) -> &str {
        &self.info.id
    }

    fn info(&self) -> AgentInfo {
        self.info.clone()
    }

    fn run_streaming(
        &self,
        mut req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
        let dialect = self.dialect;
        let binary_path = self.binary_path.clone();
        let gateway = self.gateway.clone();
        if req.binding_override.is_none()
            && let Some(orch) = &self.orchestration
        {
            req.binding_override = Some(orch.binding_for_agent(&req.agent_id));
        }

        Box::pin(async move {
            let is_internal_hidden =
                req.role_label == "LegatoHiddenSummary" || req.role_label == "LegatoBypassAsk";
            if !is_internal_hidden && let Some(ctx) = req.attention_ctx.as_ref() {
                return run_bidirectional(
                    &binary_path,
                    dialect,
                    gateway.as_deref(),
                    &req,
                    ctx,
                    &chunks,
                    None,
                )
                .await;
            }
            tokio::task::spawn_blocking(move || {
                execute_cli_subprocess(&binary_path, dialect, gateway.as_deref(), &req, &chunks)
            })
            .await
            .map_err(|err| RpcError::new(ErrorCode::InternalError, err.to_string()))?
        })
    }
}

fn first_workspace_file_anchor(cwd: &std::path::Path) -> Option<String> {
    let entries = std::fs::read_dir(cwd).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_file() {
            return Some(format!("{name}:1"));
        }
        if path.is_dir()
            && let Ok(sub) = std::fs::read_dir(&path)
        {
            for sub_entry in sub.flatten() {
                if sub_entry.path().is_file() {
                    let sub_name = sub_entry.file_name().to_string_lossy().to_string();
                    return Some(format!("{name}/{sub_name}:1"));
                }
            }
        }
    }
    None
}
