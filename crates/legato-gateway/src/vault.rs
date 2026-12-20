use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use zeroize::Zeroize;

use crate::ir::WireProtocol;
use crate::resilience::RoutingStrategy;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("encryption error: {0}")]
    Crypto(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid config: {0}")]
    Invalid(String),
}

/// Built-in third-party / unofficial provider preset for 1-click onboarding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub default_models: Vec<String>,
    pub docs_hint: String,
}

#[must_use]
pub fn builtin_presets() -> Vec<ProviderPreset> {
    vec![
        ProviderPreset {
            id: "openrouter".to_owned(),
            name: "OpenRouter".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://openrouter.ai/api/v1".to_owned(),
            default_models: vec![
                "anthropic/claude-sonnet-4.6".to_owned(),
                "openai/gpt-5.4".to_owned(),
                "google/gemini-2.5-pro".to_owned(),
                "deepseek/deepseek-r1".to_owned(),
            ],
            docs_hint: "sk-or-v1-... · 单 Key 调用全厂模型，自动经 Legato 网关跨协议适配"
                .to_owned(),
        },
        ProviderPreset {
            id: "deepseek".to_owned(),
            name: "DeepSeek".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.deepseek.com/v1".to_owned(),
            default_models: vec!["deepseek-reasoner".to_owned(), "deepseek-chat".to_owned()],
            docs_hint: "官方 DeepSeek API · 自动适配 Claude Code 与 Codex CLI".to_owned(),
        },
        ProviderPreset {
            id: "anthropic-relay".to_owned(),
            name: "Anthropic 官方 / 中转站".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://api.anthropic.com".to_owned(),
            default_models: vec![
                "claude-sonnet-4-6".to_owned(),
                "claude-opus-4-6".to_owned(),
                "claude-haiku-4-5".to_owned(),
            ],
            docs_hint: "Anthropic Messages 协议 · 同协议零损直通，同时跨协议赋能 Codex".to_owned(),
        },
        ProviderPreset {
            id: "openai-relay".to_owned(),
            name: "OpenAI 官方 / Responses 中转".to_owned(),
            protocol: WireProtocol::OpenAiResponses,
            base_url: "https://api.openai.com/v1".to_owned(),
            default_models: vec![
                "gpt-5.4".to_owned(),
                "gpt-5.3-codex".to_owned(),
                "o4-mini".to_owned(),
            ],
            docs_hint: "OpenAI Responses 协议 · Codex 零损直通，同时跨协议赋能 Claude Code"
                .to_owned(),
        },
        ProviderPreset {
            id: "openai-compat".to_owned(),
            name: "通用 OpenAI 中转站 (One-API / New-API)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://your-relay.example.com/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "填写任意第三方 /v1 地址与 API Key，点「测试并拉取模型」自动发现".to_owned(),
        },
        ProviderPreset {
            id: "gemini".to_owned(),
            name: "Google Gemini API".to_owned(),
            protocol: WireProtocol::Gemini,
            base_url: "https://generativelanguage.googleapis.com".to_owned(),
            default_models: vec!["gemini-2.5-pro".to_owned(), "gemini-2.5-flash".to_owned()],
            docs_hint: "Gemini Developer API Key · 支持 Antigravity 与跨协议调用".to_owned(),
        },
        ProviderPreset {
            id: "moonshot".to_owned(),
            name: "Moonshot Kimi".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.moonshot.cn/v1".to_owned(),
            default_models: vec!["kimi-k2-0711-preview".to_owned()],
            docs_hint: "月之暗面 Kimi API · 自动经 Legato 网关跨协议适配".to_owned(),
        },
        ProviderPreset {
            id: "zhipu".to_owned(),
            name: "智谱 GLM".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://open.bigmodel.cn/api/paas/v4".to_owned(),
            default_models: vec!["glm-4.5".to_owned(), "glm-4.5-air".to_owned()],
            docs_hint: "智谱开放平台 API".to_owned(),
        },
        ProviderPreset {
            id: "siliconflow".to_owned(),
            name: "硅基流动 SiliconFlow".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.siliconflow.cn/v1".to_owned(),
            default_models: vec![
                "deepseek-ai/DeepSeek-R1".to_owned(),
                "Qwen/Qwen3-Coder-480B-A35B-Instruct".to_owned(),
            ],
            docs_hint: "高性价比托管推理服务".to_owned(),
        },
        ProviderPreset {
            id: "kimi-coding".to_owned(),
            name: "Kimi Code (Coding Plan)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://api.kimi.com/coding/v1".to_owned(),
            default_models: vec![
                "kimi-for-coding".to_owned(),
                "kimi-k3.1-pro".to_owned(),
                "kimi-k3.1-pro-highspeed".to_owned(),
            ],
            docs_hint: "Kimi Code 官方编程套餐 API · 一份套餐跨 Claude / Codex / Kimi CLI 通用"
                .to_owned(),
        },
        ProviderPreset {
            id: "glm-coding".to_owned(),
            name: "智谱 GLM Coding Plan".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://open.bigmodel.cn/api/anthropic".to_owned(),
            default_models: vec![
                "glm-5.4".to_owned(),
                "glm-4.7".to_owned(),
                "glm-4.5".to_owned(),
            ],
            docs_hint: "智谱官方编程套餐 · Anthropic 协议直通 Claude Code 并跨协议赋能 Codex / Kimi"
                .to_owned(),
        },
        ProviderPreset {
            id: "ark-coding".to_owned(),
            name: "火山方舟 Coding Plan".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/coding/v3".to_owned(),
            default_models: vec![
                "doubao-seed-code".to_owned(),
                "deepseek-v3".to_owned(),
            ],
            docs_hint: "火山方舟官方编程套餐 · 聚合 Doubao / DeepSeek / GLM / Kimi 多模型"
                .to_owned(),
        },
        ProviderPreset {
            id: "minimax-coding".to_owned(),
            name: "MiniMax Coding Plan".to_owned(),
            protocol: WireProtocol::Anthropic,
            base_url: "https://api.minimax.io/anthropic".to_owned(),
            default_models: vec!["MiniMax-M4".to_owned(), "MiniMax-M3".to_owned()],
            docs_hint: "MiniMax M Plan 编程套餐 · 原生支持 Anthropic Prompt Caching 与跨工具复用"
                .to_owned(),
        },
        ProviderPreset {
            id: "ollama".to_owned(),
            name: "Ollama (本地模型)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "http://127.0.0.1:11434/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "本机 Ollama 推理引擎 · 无需 API Key，点击「测试连接」自动拉取本地模型"
                .to_owned(),
        },
        ProviderPreset {
            id: "lmstudio".to_owned(),
            name: "LM Studio (本地模型)".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "http://127.0.0.1:1234/v1".to_owned(),
            default_models: Vec::new(),
            docs_hint: "本机 LM Studio Local Server · 无需 API Key，自动跨协议接入全执行者"
                .to_owned(),
        },
        ProviderPreset {
            id: "volcengine".to_owned(),
            name: "火山方舟 Volcengine Ark".to_owned(),
            protocol: WireProtocol::OpenAiChat,
            base_url: "https://ark.cn-beijing.volces.com/api/v3".to_owned(),
            default_models: Vec::new(),
            docs_hint: "火山方舟推理接入点".to_owned(),
        },
    ]
}

/// Persisted (non-secret) metadata for one configured upstream API provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderRecord {
    pub id: String,
    pub name: String,
    pub preset_id: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub enabled: bool,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Ordered or load-balanced failover group across multiple providers / models.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingMember {
    pub provider_id: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingGroupRecord {
    pub id: String,
    pub name: String,
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMember>,
}

/// Zero-pollution per-agent execution source inside Legato.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AgentGatewayBinding {
    /// Default: run the agent CLI with its own native login/config untouched.
    NativeOfficial,
    /// Route this agent exclusively through Legato's independent loopback gateway
    /// using scoped child-process env injection (never mutating global ~/.claude / ~/.codex).
    LegatoGateway {
        /// Either a `provider_id` or `route:<routing_group_id>`.
        target_id: String,
        #[serde(default)]
        default_model: Option<String>,
    },
}

/// Safe public view of a provider returned over JSON-RPC (never includes plaintext API key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderView {
    pub id: String,
    pub name: String,
    pub preset_id: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub enabled: bool,
    pub has_api_key: bool,
    pub api_key_masked: Option<String>,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub extra_headers: HashMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Policy governing how Legato hands off a run when a slot hits quota / rate limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverPolicyMode {
    /// Auto-failover seamlessly for read-only runs or before any workspace file is modified;
    /// if files were already modified mid-write, pause and surface a 1-click handoff offer.
    #[default]
    SmartTiered,
    /// Always failover automatically to the next healthy slot in the chain.
    AlwaysAuto,
    /// Never failover automatically; always offer a 1-click manual handoff button.
    ManualOnly,
}

/// Unified execution slot pairing a harness (`agent_id`) with an exact compute source
/// (its own official subscription OR a specific Legato Gateway provider / routing pool).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionSlot {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub agent_id: String,
    #[serde(default = "default_native_binding")]
    pub binding: AgentGatewayBinding,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_native_binding() -> AgentGatewayBinding {
    AgentGatewayBinding::NativeOfficial
}

const fn default_true() -> bool {
    true
}

impl ExecutionSlot {
    /// Canonical runtime cooldown key distinguishing `(agent_id, binding_target)`.
    #[must_use]
    pub fn cooldown_key(&self) -> String {
        slot_cooldown_key(&self.agent_id, &self.binding)
    }
}

/// Build the canonical cooldown tracking key for an `(agent_id, binding)` pair.
#[must_use]
pub fn slot_cooldown_key(agent_id: &str, binding: &AgentGatewayBinding) -> String {
    match binding {
        AgentGatewayBinding::NativeOfficial => format!("{agent_id}::native_official"),
        AgentGatewayBinding::LegatoGateway { target_id, .. } => {
            format!("{agent_id}::gateway::{target_id}")
        }
    }
}

/// Rule matching incoming prompts/access modes to a preferred `ExecutionSlot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRouteRule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Optional filter: `"read_only"` or `"write"`; `None` matches all runs.
    #[serde(default)]
    pub access_filter: Option<String>,
    pub target: ExecutionSlot,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Persisted unified auto-routing and cross-subscription failover configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AutoRoutingConfig {
    #[serde(default)]
    pub default_slot: Option<ExecutionSlot>,
    #[serde(default)]
    pub rules: Vec<AutoRouteRule>,
    #[serde(default)]
    pub failover_chain: Vec<ExecutionSlot>,
    #[serde(default)]
    pub failover_policy: FailoverPolicyMode,
}

/// Returns `true` when `base_url` points to localhost / loopback (Ollama, LM Studio, etc.).
#[must_use]
pub fn is_loopback_url(base_url: &str) -> bool {
    let host = extract_host(base_url);
    let bare = host.split(':').next().unwrap_or_default();
    matches!(bare, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedRegistry {
    providers: Vec<ProviderRecord>,
    routing_groups: Vec<RoutingGroupRecord>,
    agent_bindings: HashMap<String, AgentGatewayBinding>,
    #[serde(default)]
    auto_routing: AutoRoutingConfig,
}

/// Mask an API key safely for UI display (`sk-a••••9xyz`).
#[must_use]
pub fn mask_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 6 {
        return "••••••".to_owned();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().rev().take(4).rev().collect();
    format!("{head}••••{tail}")
}

/// Extract normalized host[:port] from a base URL for host-scoped circuit breaking.
#[must_use]
pub fn extract_host(base_url: &str) -> String {
    let stripped = base_url
        .trim()
        .strip_prefix("https://")
        .or_else(|| base_url.trim().strip_prefix("http://"))
        .unwrap_or(base_url.trim());
    stripped
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Thread-safe encrypted credential vault + atomic provider/routing/binding store
/// rooted cleanly under `~/.legato-v2/` (completely isolated from Magpie).
#[derive(Debug)]
pub struct ProviderVault {
    home_dir: PathBuf,
    registry: RwLock<PersistedRegistry>,
    config_changed: watch::Sender<()>,
    secrets: RwLock<HashMap<String, String>>,
    master_key: [u8; 32],
}

impl ProviderVault {
    pub fn open(home_dir: impl Into<PathBuf>) -> Result<Self, VaultError> {
        let home_dir = home_dir.into();
        fs::create_dir_all(&home_dir)?;
        let master_key = load_or_create_master_key(&home_dir.join("vault.key"))?;
        let registry = load_registry(&home_dir.join("providers.json"))?;
        let secrets = load_secrets(&home_dir.join("vault.bin"), &master_key)?;
        Ok(Self {
            home_dir,
            registry: RwLock::new(registry),
            config_changed: watch::channel(()).0,
            secrets: RwLock::new(secrets),
            master_key,
        })
    }

    /// Subscribe before reading the initial provider list. Changes may coalesce.
    /// Routing, bindings and health updates do not invalidate the model catalog.
    pub fn subscribe_config_changes(&self) -> watch::Receiver<()> {
        self.config_changed.subscribe()
    }

    #[must_use]
    pub fn list_providers(&self) -> Vec<ProviderView> {
        let reg = self.registry.read().ok();
        let sec = self.secrets.read().ok();
        let Some(reg) = reg else {
            return Vec::new();
        };
        reg.providers
            .iter()
            .map(|p| {
                let raw_key = sec.as_ref().and_then(|s| s.get(&p.id));
                ProviderView {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    preset_id: p.preset_id.clone(),
                    protocol: p.protocol,
                    base_url: p.base_url.clone(),
                    enabled: p.enabled,
                    has_api_key: raw_key.is_some_and(|k| !k.is_empty()),
                    api_key_masked: raw_key.filter(|k| !k.is_empty()).map(|k| mask_secret(k)),
                    models: p.models.clone(),
                    default_model: p.default_model.clone(),
                    extra_headers: p.extra_headers.clone(),
                    created_at: p.created_at,
                    updated_at: p.updated_at,
                }
            })
            .collect()
    }

    #[must_use]
    pub fn get_provider(&self, id: &str) -> Option<(ProviderRecord, Option<String>)> {
        // Read the endpoint and credential under the same registry guard.
        let reg = self.registry.read().ok()?;
        let rec = reg.providers.iter().find(|p| p.id == id).cloned()?;
        let key = self.secrets.read().ok()?.get(id).cloned();
        Some((rec, key))
    }

    pub fn upsert_provider(
        &self,
        mut record: ProviderRecord,
        api_key: Option<String>,
    ) -> Result<ProviderView, VaultError> {
        record.base_url = record.base_url.trim().trim_end_matches('/').to_owned();
        if record.base_url.is_empty()
            || (!record.base_url.starts_with("http://") && !record.base_url.starts_with("https://"))
        {
            return Err(VaultError::Invalid(
                "base_url must start with http:// or https://".to_owned(),
            ));
        }
        if record.name.trim().is_empty() {
            return Err(VaultError::Invalid(
                "provider name cannot be empty".to_owned(),
            ));
        }
        let now = chrono::Utc::now().timestamp();
        record.updated_at = now;
        if record.created_at == 0 {
            record.created_at = now;
        }

        let id = record.id.clone();
        {
            let mut reg = self
                .registry
                .write()
                .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
            if let Some(existing) = reg.providers.iter_mut().find(|p| p.id == id) {
                record.created_at = existing.created_at;
                *existing = record;
            } else {
                reg.providers.push(record);
            }
            save_registry(&self.home_dir.join("providers.json"), &reg)?;

            if let Some(mut key_val) = api_key {
                let trimmed = key_val.trim().to_owned();
                key_val.zeroize();
                let mut sec = self
                    .secrets
                    .write()
                    .map_err(|_| VaultError::Invalid("vault lock poisoned".to_owned()))?;
                if trimmed.is_empty() {
                    sec.remove(&id);
                } else {
                    sec.insert(id.clone(), trimmed);
                }
                save_secrets(&self.home_dir.join("vault.bin"), &sec, &self.master_key)?;
            }
        }

        // Publish only after both configuration and credentials have been saved.
        self.config_changed.send_replace(());
        self.list_providers()
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(VaultError::NotFound(id))
    }

    pub fn delete_provider(&self, id: &str) -> Result<bool, VaultError> {
        let removed = {
            let mut reg = self
                .registry
                .write()
                .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
            let before = reg.providers.len();
            reg.providers.retain(|p| p.id != id);
            for grp in &mut reg.routing_groups {
                grp.members.retain(|m| m.provider_id != id);
            }
            reg.agent_bindings.retain(|_, b| match b {
                AgentGatewayBinding::NativeOfficial => true,
                AgentGatewayBinding::LegatoGateway { target_id, .. } => target_id != id,
            });
            prune_auto_routing_target(&mut reg.auto_routing, id);
            save_registry(&self.home_dir.join("providers.json"), &reg)?;
            let mut sec = self
                .secrets
                .write()
                .map_err(|_| VaultError::Invalid("vault lock poisoned".to_owned()))?;
            if sec.remove(id).is_some() {
                save_secrets(&self.home_dir.join("vault.bin"), &sec, &self.master_key)?;
            }
            reg.providers.len() < before
        };
        if removed {
            self.config_changed.send_replace(());
        }
        Ok(removed)
    }

    #[must_use]
    pub fn list_routing_groups(&self) -> Vec<RoutingGroupRecord> {
        self.registry
            .read()
            .map(|r| r.routing_groups.clone())
            .unwrap_or_default()
    }

    pub fn upsert_routing_group(
        &self,
        group: RoutingGroupRecord,
    ) -> Result<RoutingGroupRecord, VaultError> {
        if group.name.trim().is_empty() {
            return Err(VaultError::Invalid(
                "routing group name cannot be empty".to_owned(),
            ));
        }
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        if let Some(existing) = reg.routing_groups.iter_mut().find(|g| g.id == group.id) {
            *existing = group.clone();
        } else {
            reg.routing_groups.push(group.clone());
        }
        save_registry(&self.home_dir.join("providers.json"), &reg)?;
        Ok(group)
    }

    pub fn delete_routing_group(&self, id: &str) -> Result<bool, VaultError> {
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        let before = reg.routing_groups.len();
        reg.routing_groups.retain(|g| g.id != id);
        let route_ref = format!("route:{id}");
        reg.agent_bindings.retain(|_, b| match b {
            AgentGatewayBinding::NativeOfficial => true,
            AgentGatewayBinding::LegatoGateway { target_id, .. } => target_id != &route_ref,
        });
        prune_auto_routing_target(&mut reg.auto_routing, &route_ref);
        save_registry(&self.home_dir.join("providers.json"), &reg)?;
        Ok(reg.routing_groups.len() < before)
    }

    #[must_use]
    pub fn agent_bindings(&self) -> HashMap<String, AgentGatewayBinding> {
        self.registry
            .read()
            .map(|r| r.agent_bindings.clone())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn binding_for_agent(&self, agent_id: &str) -> AgentGatewayBinding {
        self.registry
            .read()
            .ok()
            .and_then(|r| r.agent_bindings.get(agent_id).cloned())
            .unwrap_or(AgentGatewayBinding::NativeOfficial)
    }

    pub fn set_agent_binding(
        &self,
        agent_id: &str,
        binding: AgentGatewayBinding,
    ) -> Result<(), VaultError> {
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        match &binding {
            AgentGatewayBinding::NativeOfficial => {
                reg.agent_bindings.remove(agent_id);
            }
            AgentGatewayBinding::LegatoGateway { .. } => {
                reg.agent_bindings.insert(agent_id.to_owned(), binding);
            }
        }
        save_registry(&self.home_dir.join("providers.json"), &reg)?;
        Ok(())
    }

    #[must_use]
    pub fn get_auto_routing(&self) -> AutoRoutingConfig {
        self.registry
            .read()
            .map(|r| r.auto_routing.clone())
            .unwrap_or_default()
    }

    pub fn set_auto_routing(&self, mut config: AutoRoutingConfig) -> Result<AutoRoutingConfig, VaultError> {
        // Ensure every rule and failover slot has a stable non-empty ID.
        for (idx, rule) in config.rules.iter_mut().enumerate() {
            if rule.id.trim().is_empty() {
                rule.id = format!("rule_{}_{}", chrono::Utc::now().timestamp_millis(), idx);
            }
            if rule.target.id.trim().is_empty() {
                rule.target.id = format!("slot_rule_{idx}");
            }
        }
        for (idx, slot) in config.failover_chain.iter_mut().enumerate() {
            if slot.id.trim().is_empty() {
                slot.id = format!("slot_{}_{}", chrono::Utc::now().timestamp_millis(), idx);
            }
        }
        if let Some(def) = config.default_slot.as_mut()
            && def.id.trim().is_empty()
        {
            def.id = "slot_default".to_owned();
        }
        let mut reg = self
            .registry
            .write()
            .map_err(|_| VaultError::Invalid("registry lock poisoned".to_owned()))?;
        reg.auto_routing = config.clone();
        save_registry(&self.home_dir.join("providers.json"), &reg)?;
        Ok(config)
    }

    /// Resolve a requested model string (supports `provider_id/model`, `route:group_id/model`,
    /// or bare `model` matching any enabled provider) into ordered `(ProviderRecord, api_key, upstream_model)` candidates.
    #[must_use]
    pub fn resolve_route(
        &self,
        requested_model: &str,
        hint_target_id: Option<&str>,
    ) -> (
        RoutingStrategy,
        Vec<(ProviderRecord, Option<String>, String)>,
    ) {
        let Ok(reg) = self.registry.read() else {
            return (RoutingStrategy::PriorityOrder, Vec::new());
        };
        let Ok(sec) = self.secrets.read() else {
            return (RoutingStrategy::PriorityOrder, Vec::new());
        };

        // 1. Explicit `route:<group_id>` prefix or hint target
        if let Some(rest) = requested_model.strip_prefix("route:") {
            let (gid, override_model) = match rest.split_once('/') {
                Some((g, m)) => (g, Some(m)),
                None => (rest, None),
            };
            if let Some(grp) = reg.routing_groups.iter().find(|g| g.id == gid) {
                let members = expand_group(grp, override_model, &reg.providers, &sec);
                if !members.is_empty() {
                    return (grp.strategy, members);
                }
            }
        }

        if let Some(hint) = hint_target_id {
            if let Some(gid) = hint.strip_prefix("route:")
                && let Some(grp) = reg.routing_groups.iter().find(|g| g.id == gid)
            {
                let ov = (!requested_model.is_empty()).then_some(requested_model);
                let members = expand_group(grp, ov, &reg.providers, &sec);
                if !members.is_empty() {
                    return (grp.strategy, members);
                }
            }
            if let Some(p) = reg.providers.iter().find(|p| p.enabled && p.id == hint) {
                let upstream_model = strip_provider_prefix(requested_model, &p.id)
                    .or_else(|| (!requested_model.is_empty()).then_some(requested_model))
                    .or(p.default_model.as_deref())
                    .or_else(|| p.models.first().map(String::as_str))
                    .unwrap_or(requested_model)
                    .to_owned();
                return (
                    RoutingStrategy::PriorityOrder,
                    vec![(p.clone(), sec.get(&p.id).cloned(), upstream_model)],
                );
            }
        }

        // 2. Explicit `provider_id/model` syntax
        if let Some((pid, model_rest)) = requested_model.split_once('/')
            && let Some(p) = reg.providers.iter().find(|p| p.enabled && p.id == pid)
        {
            return (
                RoutingStrategy::PriorityOrder,
                vec![(p.clone(), sec.get(&p.id).cloned(), model_rest.to_owned())],
            );
        }

        // 3. Match enabled providers advertising this model (multi-provider automatic failover!)
        let mut matched = Vec::new();
        for p in reg.providers.iter().filter(|p| p.enabled) {
            if p.models.iter().any(|m| m == requested_model)
                || p.default_model.as_deref() == Some(requested_model)
            {
                matched.push((
                    p.clone(),
                    sec.get(&p.id).cloned(),
                    requested_model.to_owned(),
                ));
            }
        }
        if !matched.is_empty() {
            return (RoutingStrategy::PriorityOrder, matched);
        }

        // 4. Fallback to all enabled providers in priority order with requested model or provider default
        let all_enabled: Vec<_> = reg
            .providers
            .iter()
            .filter(|p| p.enabled)
            .map(|p| {
                let mdl = if requested_model.is_empty() {
                    p.default_model
                        .clone()
                        .or_else(|| p.models.first().cloned())
                        .unwrap_or_default()
                } else {
                    requested_model.to_owned()
                };
                (p.clone(), sec.get(&p.id).cloned(), mdl)
            })
            .collect();
        (RoutingStrategy::PriorityOrder, all_enabled)
    }

    // -----------------------------------------------------------------------
    // Generic namespaced secret CRUD (used by MCP Hub env/headers/OAuth tokens)
    // -----------------------------------------------------------------------

    /// Store or update a namespaced encrypted secret (e.g. `mcp:<id>:env:<KEY>`).
    /// Passing an empty value deletes the key cleanly.
    pub fn set_secret(&self, key: &str, mut value: String) -> Result<(), VaultError> {
        let trimmed = value.trim().to_owned();
        value.zeroize();
        let mut sec = self
            .secrets
            .write()
            .map_err(|_| VaultError::Invalid("vault lock poisoned".to_owned()))?;
        if trimmed.is_empty() {
            sec.remove(key);
        } else {
            sec.insert(key.to_owned(), trimmed);
        }
        save_secrets(&self.home_dir.join("vault.bin"), &sec, &self.master_key)
    }

    /// Retrieve a decrypted secret by exact key.
    #[must_use]
    pub fn get_secret(&self, key: &str) -> Option<String> {
        self.secrets.read().ok()?.get(key).cloned()
    }

    /// Check whether a non-empty secret exists for `key`.
    #[must_use]
    pub fn has_secret(&self, key: &str) -> bool {
        self.secrets
            .read()
            .ok()
            .and_then(|s| s.get(key).map(|v| !v.is_empty()))
            .unwrap_or(false)
    }

    /// Return a UI-safe masked preview of a secret (`sk-a••••9xyz`) if present.
    #[must_use]
    pub fn masked_secret(&self, key: &str) -> Option<String> {
        self.get_secret(key)
            .filter(|v| !v.is_empty())
            .map(|v| mask_secret(&v))
    }

    /// Delete one secret by exact key. Returns `true` if a key was removed.
    pub fn delete_secret(&self, key: &str) -> Result<bool, VaultError> {
        let mut sec = self
            .secrets
            .write()
            .map_err(|_| VaultError::Invalid("vault lock poisoned".to_owned()))?;
        let removed = sec.remove(key).is_some();
        if removed {
            save_secrets(&self.home_dir.join("vault.bin"), &sec, &self.master_key)?;
        }
        Ok(removed)
    }

    /// Delete ALL secrets whose key starts with `prefix` (e.g. `mcp:<server_id>:` on uninstall).
    /// Returns the number of secret entries purged.
    pub fn delete_secrets_with_prefix(&self, prefix: &str) -> Result<usize, VaultError> {
        let mut sec = self
            .secrets
            .write()
            .map_err(|_| VaultError::Invalid("vault lock poisoned".to_owned()))?;
        let before = sec.len();
        sec.retain(|k, _| !k.starts_with(prefix));
        let removed = before.saturating_sub(sec.len());
        if removed > 0 {
            save_secrets(&self.home_dir.join("vault.bin"), &sec, &self.master_key)?;
        }
        Ok(removed)
    }

    /// List secret keys matching `prefix` (keys only — never plaintext values).
    #[must_use]
    pub fn list_secret_keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .secrets
            .read()
            .map(|s| {
                s.keys()
                    .filter(|k| k.starts_with(prefix))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        keys.sort();
        keys
    }

    /// Optional explicit user action: surgically sync a Legato gateway endpoint into global CLI config
    /// (`~/.claude/settings.json` or `~/.codex/config.toml`) with timestamped backup for 1-click rollback.
    pub fn sync_global_cli_config(
        &self,
        agent_id: &str,
        gateway_base_url: &str,
        gateway_token: &str,
        default_model: Option<&str>,
    ) -> Result<PathBuf, VaultError> {
        let user_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| VaultError::Invalid("HOME environment variable unset".to_owned()))?;
        let backup_dir = self.home_dir.join("cli-backups");
        fs::create_dir_all(&backup_dir)?;
        let ts = chrono::Utc::now().timestamp();

        match agent_id {
            "claude" => {
                let target = user_home.join(".claude").join("settings.json");
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let backup = backup_dir.join(format!("claude-settings-{ts}.json"));
                let mut doc: serde_json::Value = if target.is_file() {
                    let raw = fs::read_to_string(&target)?;
                    fs::write(&backup, &raw)?;
                    serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}))
                } else {
                    serde_json::json!({})
                };
                let env_obj = doc
                    .as_object_mut()
                    .ok_or_else(|| {
                        VaultError::Invalid("settings.json root is not object".to_owned())
                    })?
                    .entry("env")
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(map) = env_obj.as_object_mut() {
                    map.insert(
                        "ANTHROPIC_BASE_URL".to_owned(),
                        serde_json::json!(gateway_base_url),
                    );
                    map.insert(
                        "ANTHROPIC_AUTH_TOKEN".to_owned(),
                        serde_json::json!(gateway_token),
                    );
                    if let Some(mdl) = default_model.filter(|m| !m.is_empty()) {
                        map.insert("ANTHROPIC_MODEL".to_owned(), serde_json::json!(mdl));
                    }
                }
                write_atomic(&target, &serde_json::to_string_pretty(&doc)?, false)?;
                Ok(backup)
            }
            "codex" => {
                let target = user_home.join(".codex").join("config.toml");
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let backup = backup_dir.join(format!("codex-config-{ts}.toml"));
                let raw = if target.is_file() {
                    let content = fs::read_to_string(&target)?;
                    fs::write(&backup, &content)?;
                    content
                } else {
                    String::new()
                };
                let mut doc = raw
                    .parse::<toml_edit::DocumentMut>()
                    .map_err(|e| VaultError::Invalid(format!("invalid config.toml: {e}")))?;
                doc["model_provider"] = toml_edit::value("legato");
                if let Some(mdl) = default_model.filter(|m| !m.is_empty()) {
                    doc["model"] = toml_edit::value(mdl);
                }
                let providers = doc
                    .entry("model_providers")
                    .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
                if let Some(tbl) = providers.as_table_mut() {
                    let mut legato = toml_edit::Table::new();
                    legato["name"] = toml_edit::value("Legato Gateway");
                    legato["base_url"] = toml_edit::value(format!("{gateway_base_url}/v1"));
                    legato["wire_api"] = toml_edit::value("responses");
                    legato["env_key"] = toml_edit::value("LEGATO_GATEWAY_TOKEN");
                    tbl["legato"] = toml_edit::Item::Table(legato);
                }
                write_atomic(&target, &doc.to_string(), false)?;
                Ok(backup)
            }
            other => Err(VaultError::Invalid(format!(
                "global CLI sync not applicable for '{other}'"
            ))),
        }
    }

    /// Roll back the most recent global CLI config backup for `agent_id`.
    pub fn rollback_global_cli_config(&self, agent_id: &str) -> Result<PathBuf, VaultError> {
        let user_home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| VaultError::Invalid("HOME environment variable unset".to_owned()))?;
        let backup_dir = self.home_dir.join("cli-backups");
        let (prefix, target) = match agent_id {
            "claude" => ("claude-settings-", user_home.join(".claude/settings.json")),
            "codex" => ("codex-config-", user_home.join(".codex/config.toml")),
            other => {
                return Err(VaultError::Invalid(format!(
                    "no global CLI backup target for '{other}'"
                )));
            }
        };
        let mut matches: Vec<PathBuf> = fs::read_dir(&backup_dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix))
            })
            .collect();
        matches.sort();
        let latest = matches
            .pop()
            .ok_or_else(|| VaultError::NotFound(format!("no backup found for {agent_id}")))?;
        let content = fs::read_to_string(&latest)?;
        write_atomic(&target, &content, false)?;
        Ok(latest)
    }
}

fn strip_provider_prefix<'a>(model: &'a str, provider_id: &str) -> Option<&'a str> {
    model
        .strip_prefix(provider_id)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|m| !m.is_empty())
}

fn expand_group(
    grp: &RoutingGroupRecord,
    override_model: Option<&str>,
    providers: &[ProviderRecord],
    secrets: &HashMap<String, String>,
) -> Vec<(ProviderRecord, Option<String>, String)> {
    let mut out = Vec::new();
    for m in &grp.members {
        if let Some(p) = providers
            .iter()
            .find(|p| p.enabled && p.id == m.provider_id)
        {
            let mdl = m
                .model
                .as_deref()
                .or(override_model)
                .or(p.default_model.as_deref())
                .or_else(|| p.models.first().map(String::as_str))
                .unwrap_or_default()
                .to_owned();
            out.push((p.clone(), secrets.get(&p.id).cloned(), mdl));
        }
    }
    out
}

fn load_or_create_master_key(path: &Path) -> Result<[u8; 32], VaultError> {
    if path.is_file() {
        let encoded = fs::read_to_string(path)?;
        let decoded = STANDARD
            .decode(encoded.trim())
            .map_err(|e| VaultError::Crypto(e.to_string()))?;
        if decoded.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&decoded);
            return Ok(key);
        }
    }
    let mut key = [0u8; 32];
    rand::rng().fill_bytes(&mut key);
    let encoded = STANDARD.encode(key);
    write_atomic(path, &encoded, true)?;
    Ok(key)
}

fn load_registry(path: &Path) -> Result<PersistedRegistry, VaultError> {
    if !path.is_file() {
        return Ok(PersistedRegistry::default());
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

fn save_registry(path: &Path, reg: &PersistedRegistry) -> Result<(), VaultError> {
    if path.is_file() {
        let bak = path.with_extension("json.bak");
        let _ = fs::copy(path, bak);
    }
    let json = serde_json::to_string_pretty(reg)?;
    write_atomic(path, &json, true)
}

fn load_secrets(path: &Path, master_key: &[u8; 32]) -> Result<HashMap<String, String>, VaultError> {
    if !path.is_file() {
        return Ok(HashMap::new());
    }
    let blob = fs::read(path)?;
    if blob.len() < 13 {
        return Err(VaultError::Crypto("corrupt vault blob".to_owned()));
    }
    let cipher = ChaCha20Poly1305::new(&Key::from(*master_key));
    let nonce_arr: [u8; 12] = blob[..12]
        .try_into()
        .map_err(|_| VaultError::Crypto("invalid nonce length".to_owned()))?;
    let nonce = Nonce::from(nonce_arr);
    let mut plaintext = cipher
        .decrypt(&nonce, &blob[12..])
        .map_err(|_| VaultError::Crypto("vault decryption failed".to_owned()))?;
    let parsed: HashMap<String, String> = serde_json::from_slice(&plaintext)?;
    plaintext.zeroize();
    Ok(parsed)
}

fn save_secrets(
    path: &Path,
    secrets: &HashMap<String, String>,
    master_key: &[u8; 32],
) -> Result<(), VaultError> {
    let mut plaintext = serde_json::to_vec(secrets)?;
    let cipher = ChaCha20Poly1305::new(&Key::from(*master_key));
    let mut nonce_bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_slice())
        .map_err(|_| VaultError::Crypto("vault encryption failed".to_owned()))?;
    plaintext.zeroize();

    let mut blob = Vec::with_capacity(12 + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);

    let tmp = path.with_extension("bin.tmp");
    fs::write(&tmp, &blob)?;
    set_owner_only_perms(&tmp);
    fs::rename(&tmp, path)?;
    set_owner_only_perms(path);
    Ok(())
}

fn write_atomic(path: &Path, content: &str, owner_only: bool) -> Result<(), VaultError> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, content)?;
    if owner_only {
        set_owner_only_perms(&tmp);
    }
    fs::rename(&tmp, path)?;
    if owner_only {
        set_owner_only_perms(path);
    }
    Ok(())
}

fn prune_auto_routing_target(cfg: &mut AutoRoutingConfig, removed_target: &str) {
    let matches_removed = |binding: &AgentGatewayBinding| match binding {
        AgentGatewayBinding::NativeOfficial => false,
        AgentGatewayBinding::LegatoGateway { target_id, .. } => target_id == removed_target,
    };
    if let Some(def) = &cfg.default_slot
        && matches_removed(&def.binding)
    {
        cfg.default_slot = None;
    }
    cfg.failover_chain
        .retain(|slot| !matches_removed(&slot.binding));
    cfg.rules.retain(|r| !matches_removed(&r.target.binding));
}

#[cfg(unix)]
fn set_owner_only_perms(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn set_owner_only_perms(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn vault_encrypts_secrets_masks_views_and_persists_across_reopen() -> Result<(), VaultError> {
        let dir = tempdir()?;
        {
            let vault = ProviderVault::open(dir.path())?;
            let view = vault.upsert_provider(
                ProviderRecord {
                    id: "ds".to_owned(),
                    name: "DeepSeek".to_owned(),
                    preset_id: Some("deepseek".to_owned()),
                    protocol: WireProtocol::OpenAiChat,
                    base_url: "https://api.deepseek.com/v1/".to_owned(),
                    enabled: true,
                    models: vec!["deepseek-reasoner".to_owned()],
                    default_model: Some("deepseek-reasoner".to_owned()),
                    extra_headers: HashMap::new(),
                    created_at: 0,
                    updated_at: 0,
                },
                Some("sk-super-secret-token-9876".to_owned()),
            )?;
            assert!(view.has_api_key);
            assert_eq!(view.api_key_masked.as_deref(), Some("sk-s••••9876"));
            assert_eq!(view.base_url, "https://api.deepseek.com/v1");

            // Ensure raw secret never appears in providers.json or vault.bin!
            let json_raw = fs::read_to_string(dir.path().join("providers.json"))?;
            assert!(!json_raw.contains("sk-super-secret"));
            let bin_raw = fs::read(dir.path().join("vault.bin"))?;
            assert!(
                !String::from_utf8_lossy(&bin_raw).contains("sk-super-secret"),
                "ciphertext must not contain plaintext key"
            );
        }

        let reopened = ProviderVault::open(dir.path())?;
        let (rec, secret) = reopened
            .get_provider("ds")
            .ok_or_else(|| VaultError::NotFound("ds".to_owned()))?;
        assert_eq!(rec.name, "DeepSeek");
        assert_eq!(secret.as_deref(), Some("sk-super-secret-token-9876"));
        Ok(())
    }

    #[test]
    fn coding_plan_and_local_presets_and_auto_routing_persist_and_prune() -> Result<(), VaultError> {
        let presets = builtin_presets();
        for required in [
            "kimi-coding",
            "glm-coding",
            "ark-coding",
            "minimax-coding",
            "ollama",
            "lmstudio",
        ] {
            assert!(
                presets.iter().any(|p| p.id == required),
                "missing preset {required}"
            );
        }
        assert!(is_loopback_url("http://127.0.0.1:11434/v1"));
        assert!(is_loopback_url("http://localhost:1234/v1"));
        assert!(!is_loopback_url("https://api.kimi.com/coding/v1"));

        let dir = tempdir()?;
        let vault = ProviderVault::open(dir.path())?;
        vault.upsert_provider(
            ProviderRecord {
                id: "kimi_plan".to_owned(),
                name: "Kimi Code".to_owned(),
                preset_id: Some("kimi-coding".to_owned()),
                protocol: WireProtocol::OpenAiChat,
                base_url: "https://api.kimi.com/coding/v1".to_owned(),
                enabled: true,
                models: vec!["kimi-for-coding".to_owned()],
                default_model: Some("kimi-for-coding".to_owned()),
                extra_headers: HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-kimi-coding-plan".to_owned()),
        )?;

        let saved = vault.set_auto_routing(AutoRoutingConfig {
            default_slot: Some(ExecutionSlot {
                id: "s1".to_owned(),
                label: Some("Claude Official".to_owned()),
                agent_id: "claude".to_owned(),
                binding: AgentGatewayBinding::NativeOfficial,
                model: None,
                enabled: true,
            }),
            rules: vec![AutoRouteRule {
                id: "r1".to_owned(),
                name: "Coding".to_owned(),
                keywords: vec!["refactor".to_owned()],
                access_filter: Some("write".to_owned()),
                target: ExecutionSlot {
                    id: "s_kimi".to_owned(),
                    label: None,
                    agent_id: "claude".to_owned(),
                    binding: AgentGatewayBinding::LegatoGateway {
                        target_id: "kimi_plan".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    },
                    model: Some("kimi-for-coding".to_owned()),
                    enabled: true,
                },
                enabled: true,
            }],
            failover_chain: vec![
                ExecutionSlot {
                    id: "f1".to_owned(),
                    label: None,
                    agent_id: "codex".to_owned(),
                    binding: AgentGatewayBinding::NativeOfficial,
                    model: None,
                    enabled: true,
                },
                ExecutionSlot {
                    id: "f2".to_owned(),
                    label: None,
                    agent_id: "claude".to_owned(),
                    binding: AgentGatewayBinding::LegatoGateway {
                        target_id: "kimi_plan".to_owned(),
                        default_model: Some("kimi-for-coding".to_owned()),
                    },
                    model: None,
                    enabled: true,
                },
            ],
            failover_policy: FailoverPolicyMode::SmartTiered,
        })?;
        assert_eq!(saved.failover_chain.len(), 2);

        // Deleting `kimi_plan` automatically prunes dangling rules & failover slots!
        assert!(vault.delete_provider("kimi_plan")?);
        let after = vault.get_auto_routing();
        assert_eq!(after.rules.len(), 0);
        assert_eq!(after.failover_chain.len(), 1);
        assert_eq!(after.failover_chain[0].agent_id, "codex");
        Ok(())
    }
}
