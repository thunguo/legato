mod drivers;

use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use legato_gateway::{GatewayRuntime, ProviderRecord, WireProtocol};
use legato_protocol::{
    AgentAuthEvent, AgentAuthStage, AgentBinding, ErrorCode, PushEvent, RpcError,
};

use self::drivers::{run_acp_authenticate, run_claude_pty_login, run_codex_app_server_login};
use crate::execution::AgentRegistry;
use crate::infra::EventPublisher;

#[derive(Debug)]
struct ActiveAuthHandle {
    cancelled: Arc<AtomicBool>,
    child_pid: Arc<Mutex<Option<u32>>>,
}

impl ActiveAuthHandle {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.child_pid.lock()
            && let Some(pid) = *guard
        {
            let _ = Command::new("/bin/kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }
    }
}

/// Manages structured zero-leave native authentication flows (`agy` ACP `authenticate`,
/// `codex app-server` `account/login/start`, `claude auth login` PTY OAuth, and encrypted
/// Legato Vault API-key bindings).
#[derive(Debug)]
pub struct AuthFlowManager {
    active: Mutex<HashMap<String, Arc<ActiveAuthHandle>>>,
    publisher: EventPublisher,
}

impl AuthFlowManager {
    #[must_use]
    pub fn new(publisher: EventPublisher) -> Self {
        Self {
            active: Mutex::new(HashMap::new()),
            publisher,
        }
    }

    pub(super) fn emit(&self, ev: PushEvent) {
        self.publisher.emit(ev);
    }

    pub(super) fn emit_auth(&self, ev: AgentAuthEvent) {
        self.emit(PushEvent::AgentAuthUpdated(ev));
    }

    /// Cancel any in-flight login flow for `agent_id`.
    pub fn cancel(&self, agent_id: &str) -> bool {
        let handle = self
            .active
            .lock()
            .ok()
            .and_then(|mut map| map.remove(agent_id));
        if let Some(h) = handle {
            h.cancel();
            self.emit_auth(AgentAuthEvent {
                agent_id: agent_id.to_owned(),
                method_id: String::new(),
                stage: AgentAuthStage::Cancelled,
                message: "已取消登录流程".to_owned(),
                auth_url: None,
                device_code: None,
                verification_uri: None,
            });
            true
        } else {
            false
        }
    }

    pub fn cancel_all(&self) {
        let handles: Vec<Arc<ActiveAuthHandle>> = self
            .active
            .lock()
            .ok()
            .map(|mut m| m.drain().map(|(_, v)| v).collect())
            .unwrap_or_default();
        for h in handles {
            h.cancel();
        }
    }

    /// Start a structured zero-leave authentication flow for `agent_id`.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_auth(
        self: &Arc<Self>,
        agent_id: String,
        method_id: String,
        api_key: Option<String>,
        base_url: Option<String>,
        gateway: Arc<GatewayRuntime>,
        agents: Arc<AgentRegistry>,
    ) -> Result<AgentAuthEvent, RpcError> {
        // Cancel any previous in-flight flow for this agent.
        let _ = self.cancel(&agent_id);

        // 1. Inline API Key method -> encrypted Legato Vault + live probe + zero-pollution binding!
        let lower_m = method_id.to_ascii_lowercase();
        if lower_m == "api_key"
            || lower_m == "apikey"
            || lower_m == "gemini-api-key"
            || lower_m.contains("api_key")
        {
            return self
                .complete_api_key_binding(agent_id, method_id, api_key, base_url, gateway, agents)
                .await;
        }

        let Some(binary_path) = agents.binary_path_for(&agent_id) else {
            return Err(RpcError::new(
                ErrorCode::AgentUnavailable,
                format!("agent '{agent_id}' CLI is not installed yet"),
            ));
        };

        let cancelled = Arc::new(AtomicBool::new(false));
        let child_pid = Arc::new(Mutex::new(None));
        let handle = Arc::new(ActiveAuthHandle {
            cancelled: Arc::clone(&cancelled),
            child_pid: Arc::clone(&child_pid),
        });
        if let Ok(mut map) = self.active.lock() {
            map.insert(agent_id.clone(), Arc::clone(&handle));
        }

        let starting = AgentAuthEvent {
            agent_id: agent_id.clone(),
            method_id: method_id.clone(),
            stage: AgentAuthStage::Starting,
            message: format!("正在启动 {agent_id} 登录流程…"),
            auth_url: None,
            device_code: None,
            verification_uri: None,
        };
        self.emit_auth(starting.clone());

        let mgr = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            match agent_id.as_str() {
                "codex" => run_codex_app_server_login(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                "claude" => run_claude_pty_login(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                "agy" | "opencode" | "kimi" | "dsh" => run_acp_authenticate(
                    &mgr,
                    &binary_path,
                    &agent_id,
                    &method_id,
                    &cancelled,
                    &child_pid,
                    &agents,
                ),
                _ => {
                    mgr.emit_auth(AgentAuthEvent {
                        agent_id: agent_id.clone(),
                        method_id: method_id.clone(),
                        stage: AgentAuthStage::Failed,
                        message: "请使用下方「内嵌终端」完成登录".to_owned(),
                        auth_url: None,
                        device_code: None,
                        verification_uri: None,
                    });
                }
            }
            if let Ok(mut map) = mgr.active.lock() {
                map.remove(&agent_id);
            }
        });

        Ok(starting)
    }

    async fn complete_api_key_binding(
        &self,
        agent_id: String,
        method_id: String,
        api_key: Option<String>,
        base_url: Option<String>,
        gateway: Arc<GatewayRuntime>,
        agents: Arc<AgentRegistry>,
    ) -> Result<AgentAuthEvent, RpcError> {
        let key = api_key
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::new(ErrorCode::InvalidParams, "API Key cannot be empty"))?;

        let (protocol, default_url, provider_name, fallback_models) = match agent_id.as_str() {
            "claude" => (
                WireProtocol::Anthropic,
                "https://api.anthropic.com",
                "Claude API Key",
                vec![
                    "claude-sonnet-4-6".to_owned(),
                    "claude-opus-4-6".to_owned(),
                    "claude-haiku-4-5".to_owned(),
                ],
            ),
            "codex" => (
                WireProtocol::OpenAiResponses,
                "https://api.openai.com/v1",
                "OpenAI API Key",
                vec![
                    "gpt-5.4".to_owned(),
                    "gpt-5.3-codex".to_owned(),
                    "o4-mini".to_owned(),
                ],
            ),
            "agy" => (
                WireProtocol::Gemini,
                "https://generativelanguage.googleapis.com",
                "Gemini API Key",
                vec!["gemini-2.5-pro".to_owned(), "gemini-2.5-flash".to_owned()],
            ),
            "dsh" => (
                WireProtocol::OpenAiChat,
                "https://api.deepseek.com/v1",
                "DeepSeek API Key",
                vec!["deepseek-reasoner".to_owned(), "deepseek-chat".to_owned()],
            ),
            "kimi" => (
                WireProtocol::OpenAiChat,
                "https://api.moonshot.cn/v1",
                "Moonshot Kimi API Key",
                vec!["kimi-k2-0711-preview".to_owned()],
            ),
            _ => (
                WireProtocol::OpenAiChat,
                "https://api.openai.com/v1",
                "Custom API Key",
                Vec::new(),
            ),
        };

        let resolved_url = base_url
            .map(|s| s.trim().trim_end_matches('/').to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default_url.to_owned());

        let probe = gateway
            .probe_provider_models(protocol, &resolved_url, Some(&key), &HashMap::new())
            .await;

        let models = if probe.models.is_empty() {
            fallback_models
        } else {
            probe.models.clone()
        };
        let default_model = models.first().cloned();
        let provider_id = format!("direct-{agent_id}");
        let record = ProviderRecord {
            id: provider_id.clone(),
            name: provider_name.to_owned(),
            preset_id: None,
            protocol,
            base_url: resolved_url,
            enabled: true,
            models,
            default_model: default_model.clone(),
            extra_headers: HashMap::new(),
            created_at: 0,
            updated_at: 0,
        };
        gateway
            .vault
            .upsert_provider(record, Some(key))
            .map_err(|e| RpcError::new(ErrorCode::InvalidParams, e.to_string()))?;
        if let Some(orch) = agents.orchestration() {
            orch.set_agent_binding(
                &agent_id,
                AgentBinding::LegatoGateway {
                    target_id: provider_id,
                    default_model,
                },
            )
            .map_err(RpcError::from)?;
        }

        if let Some(updated) = agents.info_for(&agent_id) {
            self.emit(PushEvent::AgentStatusChanged(updated));
        }
        let msg = if probe.ok {
            format!(
                "已安全加密存入 Legato Vault 并隔离绑定（发现 {} 个模型，延迟 {}ms）",
                probe.models.len(),
                probe.latency_ms
            )
        } else {
            "已安全加密存入 Legato Vault 并隔离绑定（未自动拉取到模型列表，可稍后在供应商页测试）"
                .to_owned()
        };
        let done = AgentAuthEvent {
            agent_id,
            method_id,
            stage: AgentAuthStage::Succeeded,
            message: msg,
            auth_url: None,
            device_code: None,
            verification_uri: None,
        };
        self.emit_auth(done.clone());
        Ok(done)
    }
}

pub(super) fn finish_auth_and_refresh(
    mgr: &AuthFlowManager,
    agents: &AgentRegistry,
    agent_id: &str,
    method_id: &str,
    success_msg: &str,
) {
    let refreshed = agents.refresh();
    for info in refreshed {
        mgr.emit(PushEvent::AgentStatusChanged(info));
    }
    mgr.emit_auth(AgentAuthEvent {
        agent_id: agent_id.to_owned(),
        method_id: method_id.to_owned(),
        stage: AgentAuthStage::Succeeded,
        message: success_msg.to_owned(),
        auth_url: None,
        device_code: None,
        verification_uri: None,
    });
}
