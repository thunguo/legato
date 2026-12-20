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
                },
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
                });
            }

            let prompt_preview: String = req.prompt.chars().take(120).collect();
            let mode_note = if let Some(sid) = &req.resume_session_id {
                format!("Hot-resumed native session `{sid}`.")
            } else if req.system_context.is_some() {
                "Received structured Live Context Spine handoff packet.".to_owned()
            } else {
                "Fresh session.".to_owned()
            };

            let segments = vec![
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
            for segment in segments {
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
                full_text.push_str(&segment);
                let _ = chunks.send(segment);
            }

            let tokens_in = i64::try_from(req.prompt.len() / 4 + 16).unwrap_or(16);
            let tokens_out = i64::try_from(full_text.len() / 4 + 8).unwrap_or(32);
            let session_id = req
                .resume_session_id
                .unwrap_or_else(|| format!("demo_sess_{agent_id}"));

            Ok(AdapterRunOutput {
                full_text,
                native_session_id: Some(session_id),
                tokens_in,
                tokens_out,
                stderr_diagnostics: None,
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
