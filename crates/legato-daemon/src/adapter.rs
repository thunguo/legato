use std::env;
use std::future::Future;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use legato_gateway::{AgentGatewayBinding, GatewayRuntime};
use legato_protocol::{
    AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, AuthMethodInfo, ErrorCode,
    IsolationMode, ModelInfo, RpcError, SetupAction, SetupEvent, SetupStage,
};
use tokio::sync::mpsc;

use crate::catalog_probe::{default_auth_methods_for_agent, probe_cli_live};
use crate::mcp_hub::McpRunInjection;
use crate::protocol_bridge::{BridgeAttentionContext, run_bidirectional};
use crate::sandbox::home_dir;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct AdapterRunRequest {
    pub agent_id: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub prompt: String,
    pub system_context: Option<String>,
    pub resume_session_id: Option<String>,
    pub isolation_mode: IsolationMode,
    pub cwd: PathBuf,
    pub role_label: String,
    /// Optional per-run gateway binding override (used by Auto-Routing slots & failover chains
    /// without mutating the agent's persisted default binding).
    pub binding_override: Option<AgentGatewayBinding>,
    /// Optional interactive Attention Bus context. When present on a normal user turn,
    /// `CliStreamingAdapter` runs the Harness's live bidirectional protocol bridge so mid-run
    /// permission prompts and questions flow into the global Inbox.
    pub attention_ctx: Option<BridgeAttentionContext>,
    /// Optional process-scoped Legato MCP Hub injection (`legatod mcp --run <token>` + direct
    /// exceptions + strict mode), automatically carried across failover handoffs.
    pub mcp_injection: Option<McpRunInjection>,
}

#[derive(Debug, Clone)]
pub struct AdapterRunOutput {
    pub full_text: String,
    pub native_session_id: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub stderr_diagnostics: Option<String>,
}

/// Unified asynchronous adapter contract for external CLI agents and local demo adapters.
pub trait AgentAdapter: Send + Sync + std::fmt::Debug {
    fn id(&self) -> &str;
    fn info(&self) -> AgentInfo;
    /// Whether this adapter supports opening a concurrent read-only bypass run while
    /// another run on the same thread is suspended awaiting user input.
    fn supports_read_only_bypass(&self) -> bool {
        true
    }
    fn run_streaming(
        &self,
        req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliDialect {
    ClaudeCode,
    Codex,
    GenericAcp,
}

#[derive(Debug, Clone)]
struct CliAgentSpec {
    id: &'static str,
    display_name: &'static str,
    binary_name: &'static str,
    dialect: CliDialect,
    default_model: &'static str,
    models: &'static [&'static str],
    reasoning_efforts: &'static [&'static str],
    capabilities: AgentCapabilities,
    install_hint: &'static str,
    login_hint: &'static str,
}

const KNOWN_CLI_AGENTS: &[CliAgentSpec] = &[
    CliAgentSpec {
        id: "claude",
        display_name: "Claude Code",
        binary_name: "claude",
        dialect: CliDialect::ClaudeCode,
        default_model: "claude-sonnet-4-6",
        models: &["claude-sonnet-4-6", "claude-opus-4-6", "claude-haiku-4-5"],
        reasoning_efforts: &["low", "medium", "high"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: true,
        },
        install_hint: "npm install -g @anthropic-ai/claude-code",
        login_hint: "claude login",
    },
    CliAgentSpec {
        id: "codex",
        display_name: "Codex CLI",
        binary_name: "codex",
        dialect: CliDialect::Codex,
        default_model: "gpt-5.3-codex",
        models: &["gpt-5.3-codex", "gpt-5.2", "o4-mini"],
        reasoning_efforts: &["low", "medium", "high"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: true,
        },
        install_hint: "npm install -g @openai/codex",
        login_hint: "codex login",
    },
    CliAgentSpec {
        id: "agy",
        display_name: "Antigravity",
        binary_name: "agy",
        dialect: CliDialect::GenericAcp,
        default_model: "gemini-2.5-pro",
        models: &["gemini-2.5-pro", "gemini-2.5-flash"],
        reasoning_efforts: &["medium", "high"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: false,
        },
        install_hint: "Install Antigravity CLI and ensure `agy` is in PATH",
        login_hint: "agy",
    },
    CliAgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        binary_name: "opencode",
        dialect: CliDialect::GenericAcp,
        default_model: "default",
        models: &["default"],
        reasoning_efforts: &["medium"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: false,
            cost_reporting: true,
        },
        install_hint: "brew install anomalyco/tap/opencode",
        login_hint: "opencode auth login",
    },
    CliAgentSpec {
        id: "kimi",
        display_name: "Kimi CLI",
        binary_name: "kimi",
        dialect: CliDialect::GenericAcp,
        default_model: "kimi-k2",
        models: &["kimi-k2"],
        reasoning_efforts: &["medium"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: false,
            vision: true,
            cost_reporting: false,
        },
        install_hint: "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
        login_hint: "kimi login",
    },
    CliAgentSpec {
        id: "dsh",
        display_name: "DeepSeek CLI",
        binary_name: "dsh",
        dialect: CliDialect::GenericAcp,
        default_model: "deepseek-reasoner",
        models: &["deepseek-reasoner", "deepseek-chat"],
        reasoning_efforts: &["medium", "high"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: false,
            vision: false,
            cost_reporting: false,
        },
        install_hint: "npm install -g @deepseek-ai/dsh",
        login_hint: "Set DEEPSEEK_API_KEY in environment or configure dsh account",
    },
    CliAgentSpec {
        id: "pi",
        display_name: "Pi Agent",
        binary_name: "pi",
        dialect: CliDialect::GenericAcp,
        default_model: "default",
        models: &["default"],
        reasoning_efforts: &["medium"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            // Verified against Pi v1.10.0 (`docs/security.md`): built-in tools execute without
            // a per-tool approval prompt (read-only mode enforces `--tools read,grep,find,ls`).
            tool_permissions: false,
            structured_diff: true,
            vision: false,
            cost_reporting: false,
        },
        install_hint: "npm install -g @earendil-works/pi-coding-agent",
        login_hint: "pi login",
    },
];

/// Deterministic local streaming adapter used for offline tests and zero-CLI-wall Studio Demo.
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
    fn from_info(info: AgentInfo, chunk_delay: Duration) -> Self {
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
}

impl CliStreamingAdapter {
    #[must_use]
    pub fn new(
        info: AgentInfo,
        dialect: CliDialect,
        binary_path: PathBuf,
        gateway: Option<Arc<GatewayRuntime>>,
    ) -> Self {
        Self {
            info,
            dialect,
            binary_path,
            gateway,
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
        req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
        let dialect = self.dialect;
        let binary_path = self.binary_path.clone();
        let gateway = self.gateway.clone();

        Box::pin(async move {
            let is_internal_hidden = req.role_label == "LegatoHiddenSummary"
                || req.role_label == "LegatoBypassAsk";
            if !is_internal_hidden
                && let Some(ctx) = req.attention_ctx.as_ref()
            {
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

/// Pure, testable zero-pollution scoped environment variables, prefix CLI args, and optional
/// ephemeral scoped config file injected ONLY into Legato-spawned child processes
/// (never mutates global `~/.claude`, `~/.codex`, `~/.kimi-code`, `~/.config/opencode`, `~/.pi`, or `~/.dsh`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopedGatewayInjection {
    pub env: Vec<(String, String)>,
    pub prefix_args: Vec<String>,
    /// Optional `(env_var_name, relative_file_name, file_content)` materialized into a per-run
    /// ephemeral directory that is automatically deleted when the child process exits.
    pub scoped_config_env: Option<(String, String, String)>,
    /// Optional CLI flag (e.g. `"--patch"` for `dsh`) passed with the materialized scoped config file path.
    pub scoped_file_flag: Option<String>,
}

fn merged_loopback_no_proxy() -> String {
    let existing = env::var("NO_PROXY")
        .or_else(|_| env::var("no_proxy"))
        .unwrap_or_default();
    let mut parts: Vec<String> = existing
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    for host in ["127.0.0.1", "localhost"] {
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(host)) {
            parts.push(host.to_owned());
        }
    }
    parts.join(",")
}

#[must_use]
pub fn build_scoped_gateway_injection(
    dialect: CliDialect,
    agent_id: &str,
    target_base_url: &str,
    gateway_token: &str,
    model_hint: Option<&str>,
) -> ScopedGatewayInjection {
    let mut env = Vec::new();
    let mut prefix_args = Vec::new();
    let mut scoped_config_env = None;
    let mut scoped_file_flag = None;
    let effective_model = model_hint
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
        .unwrap_or("default");
    let v1 = format!("{target_base_url}/v1");
    let no_proxy = merged_loopback_no_proxy();
    env.push(("NO_PROXY".to_owned(), no_proxy.clone()));
    env.push(("no_proxy".to_owned(), no_proxy));

    match dialect {
        CliDialect::ClaudeCode => {
            env.push(("ANTHROPIC_BASE_URL".to_owned(), target_base_url.to_owned()));
            env.push(("ANTHROPIC_AUTH_TOKEN".to_owned(), gateway_token.to_owned()));
            env.push(("ANTHROPIC_API_KEY".to_owned(), String::new()));
            env.push((
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_owned(),
                "1".to_owned(),
            ));
        }
        CliDialect::Codex => {
            prefix_args.extend([
                "-c".to_owned(),
                "model_provider=\"legato\"".to_owned(),
                "-c".to_owned(),
                "model_providers.legato.name=\"Legato Gateway\"".to_owned(),
                "-c".to_owned(),
                format!("model_providers.legato.base_url=\"{v1}\""),
                "-c".to_owned(),
                "model_providers.legato.env_key=\"LEGATO_GATEWAY_TOKEN\"".to_owned(),
                "-c".to_owned(),
                "model_providers.legato.wire_api=\"responses\"".to_owned(),
            ]);
            env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
        }
        CliDialect::GenericAcp => match agent_id {
            "agy" => {
                // Live-verified against `agy` v1.5.3: `--no-server` isolates process env and
                // `--settings '{"modelProvider":"gemini"}'` routes Gemini API calls directly to
                // `GOOGLE_GEMINI_BASE_URL` with `x-goog-api-key: GEMINI_API_KEY`.
                prefix_args.extend([
                    "--no-server".to_owned(),
                    "--settings".to_owned(),
                    r#"{"modelProvider":"gemini"}"#.to_owned(),
                ]);
                env.push((
                    "GOOGLE_GEMINI_BASE_URL".to_owned(),
                    target_base_url.to_owned(),
                ));
                env.push(("GEMINI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "kimi" => {
                // Live-verified against `kimi` (Kimi Code CLI v2.10.1):
                // Scoped ephemeral `KIMI_CODE_HOME/config.toml` declaring explicit `protocol = "openai"`,
                // plus non-secret user settings copied from `~/.kimi-code` without mutating global config.
                let escaped_url = v1.replace('"', "\\\"");
                let escaped_model = effective_model.replace('"', "\\\"");
                let toml_cfg = format!(
                    "default_model = \"legato_default\"\n\n\
                     [providers.legato]\n\
                     type = \"openai_legacy\"\n\
                     base_url = \"{escaped_url}\"\n\
                     api_key_env = \"LEGATO_GATEWAY_TOKEN\"\n\n\
                     [models.legato_default]\n\
                     provider = \"legato\"\n\
                     model = \"{escaped_model}\"\n\
                     protocol = \"openai\"\n\
                     max_context_size = 128000\n"
                );
                scoped_config_env = Some((
                    "KIMI_CODE_HOME".to_owned(),
                    "config.toml".to_owned(),
                    toml_cfg,
                ));
                // Do NOT set legacy `KIMI_BASE_URL` / `KIMI_MODEL_NAME` here: Kimi Code v2.10+
                // treats those as a synthetic `__kimi_env__` provider that overrides `config.toml`
                // and rejects `api_key_env` resolution.
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
            }
            "opencode" => {
                // Live-verified against `opencode` v1.19.6:
                // Zero-pollution inline JSON override via official `OPENCODE_CONFIG_CONTENT`.
                let cfg_json = serde_json::json!({
                    "$schema": "https://opencode.ai/config.json",
                    "provider": {
                        "legato": {
                            "npm": "@ai-sdk/openai-compatible",
                            "name": "Legato Gateway",
                            "options": {
                                "baseURL": v1,
                                "apiKey": gateway_token,
                            },
                            "models": {
                                effective_model: { "name": effective_model }
                            }
                        }
                    },
                    "model": format!("legato/{effective_model}"),
                })
                .to_string();
                env.push(("OPENCODE_CONFIG_CONTENT".to_owned(), cfg_json));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "pi" => {
                // Live-verified against `pi` v1.10.0 (`@earendil-works/pi-coding-agent`):
                // Scoped ephemeral `PI_CODING_AGENT_DIR/models.json` — zero global `~/.pi` mutation.
                let models_json = serde_json::json!({
                    "providers": {
                        "legato": {
                            "baseUrl": v1,
                            "api": "openai-completions",
                            "apiKey": "$LEGATO_GATEWAY_TOKEN",
                            "models": [{
                                "id": effective_model,
                                "name": effective_model,
                                "contextWindow": 128_000
                            }]
                        }
                    }
                })
                .to_string();
                scoped_config_env = Some((
                    "PI_CODING_AGENT_DIR".to_owned(),
                    "models.json".to_owned(),
                    models_json,
                ));
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            "dsh" => {
                // Live-verified against `@deepseek-ai/dsh` v0.3.0-rc.4 (DeepSeek Harness):
                // Ephemeral `DSH_HOME` + Cordis `--patch` overlay configuring `llm-pi-ai` and
                // `agent-default-model` for this run only — zero global `~/.dsh` mutation.
                let escaped_url = v1.replace('"', "\\\"");
                let escaped_model = effective_model.replace('"', "\\\"");
                let patch_yaml = format!(
                    "- id: llm-pi-ai\n\
                     \x20\x20config:\n\
                     \x20\x20\x20\x20providers:\n\
                     \x20\x20\x20\x20\x20\x20legato:\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20displayName: Legato Gateway\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20apiKeyEnv: LEGATO_GATEWAY_TOKEN\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20api: openai-completions\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20baseURL: \"{escaped_url}\"\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20models:\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20- id: \"{escaped_model}\"\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20contextWindow: 128000\n\
                     \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20\x20maxTokens: 16384\n\
                     - id: agent-default-model\n\
                     \x20\x20config:\n\
                     \x20\x20\x20\x20provider: legato\n\
                     \x20\x20\x20\x20model: \"{escaped_model}\"\n"
                );
                scoped_config_env = Some((
                    "DSH_HOME".to_owned(),
                    "legato-gateway.yml".to_owned(),
                    patch_yaml,
                ));
                scoped_file_flag = Some("--patch".to_owned());
                env.push(("LEGATO_GATEWAY_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("DEEPSEEK_BASE_URL".to_owned(), v1.clone()));
                env.push(("DEEPSEEK_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
            }
            _ => {
                env.push(("OPENAI_BASE_URL".to_owned(), v1));
                env.push(("OPENAI_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("ANTHROPIC_BASE_URL".to_owned(), target_base_url.to_owned()));
                env.push(("ANTHROPIC_AUTH_TOKEN".to_owned(), gateway_token.to_owned()));
                env.push(("DEEPSEEK_API_KEY".to_owned(), gateway_token.to_owned()));
                env.push(("MOONSHOT_API_KEY".to_owned(), gateway_token.to_owned()));
            }
        },
    }
    ScopedGatewayInjection {
        env,
        prefix_args,
        scoped_config_env,
        scoped_file_flag,
    }
}

/// Safely copy non-secret Kimi Code user preferences (such as `tui.toml`, `theme.json`,
/// `preferences.json`, `keybindings.json`, `prompts/`) into an ephemeral `KIMI_CODE_HOME`
/// directory without copying `config.toml`, credentials, tokens, sessions, or symlinks,
/// and without ever mutating the user's real directory.
pub fn copy_kimi_non_secret_user_settings(src_dir: &Path, dst_dir: &Path) {
    const MAX_FILE_BYTES: u64 = 256 * 1024;
    if !src_dir.is_dir() {
        return;
    }
    copy_non_secret_dir_recursive(src_dir, dst_dir, 0, MAX_FILE_BYTES);
}

fn is_sensitive_or_excluded_kimi_entry(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "config.toml" || lower.starts_with('.') {
        return true;
    }
    if lower == "keybindings.json" || lower == "keybindings.toml" {
        return false;
    }
    const BLOCKED_SUBSTRINGS: &[&str] = &[
        "auth", "cred", "token", "secret", "key", "oauth", "session", "cookie", "env", "history",
        "log", "cache", "tmp", "bin", "mcp", "device", "region",
    ];
    if BLOCKED_SUBSTRINGS.iter().any(|s| lower.contains(s)) {
        return true;
    }
    const BLOCKED_EXTS: &[&str] = &[".pem", ".p12", ".crt", ".sqlite", ".db", ".lock", ".pid"];
    BLOCKED_EXTS.iter().any(|ext| lower.ends_with(ext))
}

fn copy_non_secret_dir_recursive(src_dir: &Path, dst_dir: &Path, depth: usize, max_bytes: u64) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if is_sensitive_or_excluded_kimi_entry(name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let dst_path = dst_dir.join(name);
        if file_type.is_file() {
            if meta.len() <= max_bytes && !dst_path.exists() {
                let _ = std::fs::copy(entry.path(), &dst_path);
            }
        } else if file_type.is_dir() && depth < 2 && name.eq_ignore_ascii_case("prompts") {
            let _ = std::fs::create_dir_all(&dst_path);
            copy_non_secret_dir_recursive(&entry.path(), &dst_path, depth + 1, max_bytes);
        }
    }
}

/// RAII cleanup guard for ephemeral per-run scoped CLI config directories.
struct ScopedDirGuard(PathBuf);

impl Drop for ScopedDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn execute_cli_subprocess(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    chunks: &mpsc::UnboundedSender<String>,
) -> Result<AdapterRunOutput, RpcError> {
    execute_cli_subprocess_with_home(binary_path, dialect, gateway, req, chunks, None)
}

fn execute_cli_subprocess_with_home(
    binary_path: &Path,
    dialect: CliDialect,
    gateway: Option<&GatewayRuntime>,
    req: &AdapterRunRequest,
    chunks: &mpsc::UnboundedSender<String>,
    user_home_override: Option<&Path>,
) -> Result<AdapterRunOutput, RpcError> {
    let mut cmd = Command::new(binary_path);
    cmd.current_dir(if req.cwd.is_dir() {
        req.cwd.as_path()
    } else {
        Path::new(".")
    })
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    if let Some(fake_home) = user_home_override {
        cmd.env("HOME", fake_home);
    }

    // Scoped zero-pollution Legato Gateway injection (respects per-run `binding_override`
    // for Auto-Routing / Failover slots, falling back to agent's default binding).
    let mut resolved_model = req.model.clone();
    let mut using_gateway = false;
    let mut _scoped_guards: Vec<ScopedDirGuard> = Vec::new();
    let mut scoped_file_arg: Option<(String, PathBuf)> = None;
    let mut deferred_prefix_args: Vec<String> = Vec::new();

    if let Some(gw) = gateway {
        let effective_binding = req
            .binding_override
            .clone()
            .unwrap_or_else(|| gw.vault.binding_for_agent(&req.agent_id));
        if let AgentGatewayBinding::LegatoGateway {
            target_id,
            default_model,
        } = effective_binding
        {
            using_gateway = true;
            if resolved_model
                .as_deref()
                .is_none_or(|m| m.is_empty() || m == "default")
            {
                resolved_model = default_model;
            }
            let target_url = if req.agent_id == "agy" {
                gw.target_base_url_with_model(&target_id, resolved_model.as_deref())
            } else {
                gw.target_base_url(&target_id)
            };
            let inj = build_scoped_gateway_injection(
                dialect,
                &req.agent_id,
                &target_url,
                &gw.token,
                resolved_model.as_deref(),
            );
            for (k, v) in inj.env {
                cmd.env(k, v);
            }
            deferred_prefix_args = inj.prefix_args;
            if let Some((env_key, filename, content)) = inj.scoped_config_env {
                let unique = format!(
                    "legato_scoped_{}_{}_{}",
                    req.agent_id,
                    std::process::id(),
                    chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
                );
                let dir = std::env::temp_dir().join(unique);
                if std::fs::create_dir_all(&dir).is_ok() {
                    if req.agent_id == "kimi" {
                        let base_home = user_home_override
                            .map(Path::to_path_buf)
                            .or_else(home_dir);
                        if let Some(home) = base_home {
                            let kimi_src = if home.join(".kimi-code").is_dir() {
                                home.join(".kimi-code")
                            } else {
                                home.join(".kimi")
                            };
                            copy_kimi_non_secret_user_settings(&kimi_src, &dir);
                        }
                    }
                    let file_path = dir.join(&filename);
                    if std::fs::write(&file_path, content).is_ok() {
                        cmd.env(env_key, &dir);
                        if let Some(flag) = inj.scoped_file_flag {
                            scoped_file_arg = Some((flag, file_path));
                        }
                        _scoped_guards.push(ScopedDirGuard(dir));
                    }
                }
            }
        }
    }

    for arg in deferred_prefix_args {
        cmd.arg(arg);
    }

    let combined_prompt = match &req.system_context {
        Some(ctx) if dialect != CliDialect::ClaudeCode => {
            format!("{ctx}\n\n---\n\nUser request:\n{}", req.prompt)
        }
        _ => req.prompt.clone(),
    };

    match dialect {
        CliDialect::ClaudeCode => {
            cmd.args(["-p", "--output-format", "stream-json", "--verbose"]);
            if let Some(model) = &resolved_model
                && !model.is_empty()
                && model != "default"
            {
                cmd.args(["--model", model]);
            }
            if let Some(effort) = &req.reasoning_effort
                && !effort.is_empty()
            {
                cmd.args(["--effort", effort]);
            }
            if let Some(sid) = &req.resume_session_id {
                cmd.args(["--resume", sid]);
            }
            if let Some(ctx) = &req.system_context {
                cmd.args(["--append-system-prompt", ctx]);
            }
            cmd.arg(&req.prompt);
        }
        CliDialect::Codex => {
            if let Some(sid) = &req.resume_session_id {
                cmd.args(["exec", "resume", sid, "--json"]);
            } else {
                cmd.args(["exec", "--json", "--skip-git-repo-check"]);
                let sandbox = match req.isolation_mode {
                    IsolationMode::ReadOnly => "read-only",
                    IsolationMode::DirectSnapshot | IsolationMode::WorktreeCow => "workspace-write",
                };
                cmd.args(["-s", sandbox]);
            }
            cmd.arg("-C").arg(&req.cwd);
            if let Some(model) = &resolved_model
                && !model.is_empty()
            {
                cmd.args(["-m", model]);
            }
            if let Some(effort) = &req.reasoning_effort
                && !effort.is_empty()
            {
                cmd.args(["-c", &format!("model_reasoning_effort=\"{effort}\"")]);
            }
            cmd.arg(&combined_prompt);
        }
        CliDialect::GenericAcp => {
            // Isolate XDG state/cache/data per run so custom ACP binaries never touch user home.
            let xdg_tmp = std::env::temp_dir().join(format!(
                "legato_xdg_{}_{}_{}",
                req.agent_id,
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            if std::fs::create_dir_all(&xdg_tmp).is_ok() {
                cmd.env("XDG_STATE_HOME", &xdg_tmp);
                cmd.env("XDG_CACHE_HOME", &xdg_tmp);
                cmd.env("XDG_DATA_HOME", &xdg_tmp);
                if using_gateway && req.agent_id == "opencode" {
                    // OpenCode auto-rewrites `$XDG_CONFIG_HOME/opencode/opencode.json` on boot to
                    // inject `$schema`; isolating `XDG_CONFIG_HOME` when using `OPENCODE_CONFIG_CONTENT`
                    // guarantees zero mutation of the user's global `~/.config/opencode/opencode.json`.
                    cmd.env("XDG_CONFIG_HOME", &xdg_tmp);
                }
                _scoped_guards.push(ScopedDirGuard(xdg_tmp));
            }
            match req.agent_id.as_str() {
                "agy" => {
                    cmd.args(["--output-format", "text"]);
                    if !using_gateway
                        && let Some(model) = &resolved_model
                        && !model.is_empty()
                    {
                        cmd.args(["--model", model]);
                    }
                    if let Some(effort) = &req.reasoning_effort
                        && !effort.is_empty()
                    {
                        cmd.args(["--effort", effort]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "kimi" => {
                    if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                        && !using_gateway
                    {
                        cmd.args(["-m", model]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "opencode" => {
                    cmd.arg("run");
                    if using_gateway {
                        let m = resolved_model
                            .as_deref()
                            .filter(|s| !s.is_empty() && *s != "default")
                            .unwrap_or("default");
                        cmd.args(["--model", &format!("legato/{m}")]);
                    } else if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                    {
                        cmd.args(["--model", model]);
                    }
                    cmd.arg(&combined_prompt);
                }
                "pi" => {
                    if let Some(sid) = &req.resume_session_id {
                        cmd.args(["--session", sid]);
                    } else {
                        cmd.arg("--no-session");
                    }
                    if using_gateway {
                        let m = resolved_model
                            .as_deref()
                            .filter(|s| !s.is_empty() && *s != "default")
                            .unwrap_or("default");
                        cmd.args(["--provider", "legato", "--model", m]);
                    } else if let Some(model) = &resolved_model
                        && !model.is_empty()
                        && model != "default"
                    {
                        cmd.args(["--model", model]);
                    }
                    cmd.args(["-p", &combined_prompt]);
                }
                "dsh" => {
                    cmd.args(["--profile", "headless"]);
                    if let Some((flag, path)) = &scoped_file_arg {
                        cmd.arg(flag).arg(path);
                    }
                    cmd.arg(&combined_prompt);
                }
                _ => {
                    cmd.arg(&combined_prompt);
                }
            }
        }
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| RpcError::new(ErrorCode::AgentUnavailable, err.to_string()))?;

    let stderr_handle = child.stderr.take().map(|stderr| {
        std::thread::spawn(move || {
            let mut buf = String::new();
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                buf.push_str(&line);
                buf.push('\n');
            }
            buf
        })
    });

    let mut full_text = String::new();
    let mut native_session_id: Option<String> = req.resume_session_id.clone();
    let mut tokens_in = 0i64;
    let mut tokens_out = 0i64;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parsed = match dialect {
                CliDialect::ClaudeCode => parse_claude_stream_line(trimmed),
                CliDialect::Codex => parse_codex_stream_line(trimmed),
                CliDialect::GenericAcp => ParsedStreamLine {
                    text: Some(format!("{line}\n")),
                    session_id: None,
                    tokens_in: None,
                    tokens_out: None,
                },
            };
            if let Some(sid) = parsed.session_id {
                native_session_id = Some(sid);
            }
            if let Some(tin) = parsed.tokens_in {
                tokens_in = tin;
            }
            if let Some(tout) = parsed.tokens_out {
                tokens_out = tout;
            }
            if let Some(text) = parsed.text
                && !text.is_empty()
            {
                full_text.push_str(&text);
                let _ = chunks.send(text);
            }
        }
    }

    let status = child
        .wait()
        .map_err(|err| RpcError::new(ErrorCode::AgentExecutionFailed, err.to_string()))?;
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .filter(|s| !s.trim().is_empty());

    if !status.success() {
        let detail = stderr_text.unwrap_or_else(|| {
            format!(
                "{} exited with status {}",
                binary_path.display(),
                status.code().unwrap_or(-1)
            )
        });
        return Err(RpcError::new(ErrorCode::AgentExecutionFailed, detail));
    }

    Ok(AdapterRunOutput {
        full_text,
        native_session_id,
        tokens_in,
        tokens_out,
        stderr_diagnostics: stderr_text,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedStreamLine {
    pub text: Option<String>,
    pub session_id: Option<String>,
    pub tokens_in: Option<i64>,
    pub tokens_out: Option<i64>,
}

/// Parse one JSONL event emitted by `claude -p --output-format stream-json --verbose`.
#[must_use]
pub fn parse_claude_stream_line(line: &str) -> ParsedStreamLine {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
        return ParsedStreamLine {
            text: Some(format!("{line}\n")),
            ..Default::default()
        };
    };

    let mut out = ParsedStreamLine {
        session_id: val
            .get("session_id")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        ..Default::default()
    };

    match val.get("type").and_then(|v| v.as_str()) {
        Some("content_block_delta") => {
            out.text = val
                .pointer("/delta/text")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        Some("assistant") => {
            if let Some(parts) = val.pointer("/message/content").and_then(|v| v.as_array()) {
                let joined: String = parts
                    .iter()
                    .filter_map(|p| {
                        (p.get("type").and_then(|t| t.as_str()) == Some("text"))
                            .then(|| p.get("text").and_then(|t| t.as_str()))
                            .flatten()
                    })
                    .collect();
                if !joined.is_empty() {
                    out.text = Some(joined);
                }
            }
        }
        Some("result") => {
            out.tokens_in = val.pointer("/usage/input_tokens").and_then(|v| v.as_i64());
            out.tokens_out = val.pointer("/usage/output_tokens").and_then(|v| v.as_i64());
        }
        _ => {}
    }

    out
}

/// Parse one JSONL event emitted by `codex exec --json`.
#[must_use]
pub fn parse_codex_stream_line(line: &str) -> ParsedStreamLine {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
        return ParsedStreamLine {
            text: Some(format!("{line}\n")),
            ..Default::default()
        };
    };

    let mut out = ParsedStreamLine {
        session_id: val
            .get("thread_id")
            .or_else(|| val.get("session_id"))
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        ..Default::default()
    };

    match val.get("type").and_then(|v| v.as_str()) {
        Some("item.completed") => {
            if val.pointer("/item/type").and_then(|v| v.as_str()) == Some("agent_message") {
                out.text = val
                    .pointer("/item/text")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned);
            }
        }
        Some("agent_message_delta") | Some("item.delta") => {
            out.text = val
                .get("delta")
                .or_else(|| val.pointer("/item/text"))
                .and_then(|v| v.as_str())
                .map(str::to_owned);
        }
        Some("turn.completed") => {
            out.tokens_in = val.pointer("/usage/input_tokens").and_then(|v| v.as_i64());
            out.tokens_out = val.pointer("/usage/output_tokens").and_then(|v| v.as_i64());
        }
        _ => {}
    }

    out
}

/// Registry holding discovered CLI adapters plus the built-in Studio Demo adapter.
#[derive(Debug)]
pub struct AgentRegistry {
    adapters: RwLock<Vec<Arc<dyn AgentAdapter>>>,
    gateway: Option<Arc<GatewayRuntime>>,
    allow_mock_fallback: bool,
    live_cli_execution: bool,
    chunk_delay: Duration,
}

impl AgentRegistry {
    /// Discover installed agent CLIs + local auth credentials without slow blocking.
    #[must_use]
    pub fn discover(
        allow_mock_fallback: bool,
        live_cli_execution: bool,
        chunk_delay: Duration,
        gateway: Option<Arc<GatewayRuntime>>,
    ) -> Self {
        let adapters =
            build_discovered_adapters(live_cli_execution, chunk_delay, false, gateway.clone());
        Self {
            adapters: RwLock::new(adapters),
            gateway,
            allow_mock_fallback,
            live_cli_execution,
            chunk_delay,
        }
    }

    /// Re-probe local binaries, auth status, and live dynamic model catalogs in parallel.
    pub fn refresh(&self) -> Vec<AgentInfo> {
        let fresh = build_discovered_adapters(
            self.live_cli_execution,
            self.chunk_delay,
            self.live_cli_execution,
            self.gateway.clone(),
        );
        if let Ok(mut guard) = self.adapters.write() {
            *guard = fresh;
        }
        self.list()
    }

    /// Dynamically overlay any active Legato Gateway binding onto `base` in 0ms without re-probing CLIs.
    fn project_info(&self, mut info: AgentInfo) -> AgentInfo {
        let Some(gw) = &self.gateway else {
            return info;
        };
        if info.id == "legato-demo" {
            return info;
        }
        let binding = gw.vault.binding_for_agent(&info.id);
        match binding {
            AgentGatewayBinding::NativeOfficial => {
                info.active_binding = Some(AgentBinding::NativeOfficial);
                info
            }
            AgentGatewayBinding::LegatoGateway {
                target_id,
                default_model,
            } => {
                info.active_binding = Some(AgentBinding::LegatoGateway {
                    target_id: target_id.clone(),
                    default_model: default_model.clone(),
                });
                let (label, target_models, target_default) =
                    resolve_gateway_target_models(gw, &target_id, default_model.as_deref());

                // An agent with a binary (or in mock/test mode) bound to an enabled Legato Gateway
                // target is immediately Ready without requiring native CLI login!
                if info.availability != AgentAvailability::MissingCli || !self.live_cli_execution {
                    info.availability = AgentAvailability::Ready;
                    info.diagnostics = None;
                }
                info.auth_source = Some(format!("legato_gateway:{label}"));
                if !target_models.is_empty() {
                    let effs = if info.reasoning_efforts.is_empty() {
                        vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()]
                    } else {
                        info.reasoning_efforts.clone()
                    };
                    let chosen_default = target_default.or_else(|| target_models.first().cloned());
                    info.model_catalog = target_models
                        .iter()
                        .map(|m| ModelInfo {
                            id: m.clone(),
                            display_name: m.clone(),
                            is_default: chosen_default.as_deref() == Some(m.as_str()),
                            reasoning_efforts: effs.clone(),
                            default_effort: effs.first().cloned(),
                            release_date: None,
                        })
                        .collect();
                    info.models = target_models;
                    info.default_model = chosen_default;
                    info.reasoning_efforts = effs;
                }
                info
            }
        }
    }

    #[must_use]
    pub fn list(&self) -> Vec<AgentInfo> {
        self.adapters
            .read()
            .map(|g| g.iter().map(|a| self.project_info(a.info())).collect())
            .unwrap_or_default()
    }

    #[must_use]
    pub fn info_for(&self, agent_id: &str) -> Option<AgentInfo> {
        self.list().into_iter().find(|a| a.id == agent_id)
    }

    #[must_use]
    pub fn binary_path_for(&self, agent_id: &str) -> Option<PathBuf> {
        let spec = KNOWN_CLI_AGENTS.iter().find(|s| s.id == agent_id)?;
        binary_in_path(spec.binary_name)
    }

    #[must_use]
    pub fn count_ready(&self) -> usize {
        self.list()
            .iter()
            .filter(|a| {
                matches!(
                    a.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                )
            })
            .count()
    }

    pub fn resolve(&self, agent_id: &str) -> Result<Arc<dyn AgentAdapter>, RpcError> {
        self.resolve_for_binding(agent_id, None)
    }

    /// Resolve an adapter taking an optional per-run `binding_override` into account.
    /// A slot backed by `LegatoGateway` is executable as long as the CLI binary is installed
    /// (even if the user never authenticated that CLI's native official account!).
    pub fn resolve_for_binding(
        &self,
        agent_id: &str,
        binding_override: Option<&AgentGatewayBinding>,
    ) -> Result<Arc<dyn AgentAdapter>, RpcError> {
        let guard = self
            .adapters
            .read()
            .map_err(|_| RpcError::new(ErrorCode::InternalError, "agent registry lock poisoned"))?;
        if let Some(adapter) = guard.iter().find(|a| a.id() == agent_id) {
            let raw = adapter.info();
            let projected = self.project_info(raw.clone());
            let gateway_override_ready = matches!(
                binding_override,
                Some(AgentGatewayBinding::LegatoGateway { .. })
            ) && (raw.availability != AgentAvailability::MissingCli
                || !self.live_cli_execution);
            if gateway_override_ready
                || matches!(
                    projected.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                )
                || self.allow_mock_fallback
            {
                return Ok(Arc::clone(adapter));
            }
            return Err(RpcError::new(
                ErrorCode::AgentUnavailable,
                format!("agent '{agent_id}' is not installed or authenticated"),
            ));
        }
        if self.allow_mock_fallback
            && let Some(demo) = guard.iter().find(|a| a.id() == "legato-demo")
        {
            return Ok(Arc::clone(demo));
        }
        Err(RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("unknown agent '{agent_id}'"),
        ))
    }

    /// Check whether a specific `(agent_id, binding)` execution slot is currently runnable.
    #[must_use]
    pub fn is_slot_ready(&self, agent_id: &str, binding: &AgentGatewayBinding) -> bool {
        let Ok(guard) = self.adapters.read() else {
            return false;
        };
        let Some(adapter) = guard.iter().find(|a| a.id() == agent_id) else {
            return false;
        };
        let raw = adapter.info();
        match binding {
            AgentGatewayBinding::NativeOfficial => {
                matches!(
                    raw.availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                ) || self.allow_mock_fallback
            }
            AgentGatewayBinding::LegatoGateway { target_id, .. } => {
                let binary_ok =
                    raw.availability != AgentAvailability::MissingCli || !self.live_cli_execution;
                let target_ok = self.gateway.as_ref().is_some_and(|gw| {
                    if let Some(gid) = target_id.strip_prefix("route:") {
                        gw.vault
                            .list_routing_groups()
                            .iter()
                            .any(|g| g.id == gid && !g.members.is_empty())
                    } else {
                        gw.vault
                            .get_provider(target_id)
                            .is_some_and(|(p, _)| p.enabled)
                    }
                });
                binary_ok && target_ok
            }
        }
    }

    #[must_use]
    pub fn gateway(&self) -> Option<Arc<GatewayRuntime>> {
        self.gateway.clone()
    }

    /// Insert or replace an adapter dynamically (used in tests for deterministic failover verification).
    pub fn register_custom(&self, adapter: Arc<dyn AgentAdapter>) {
        if let Ok(mut guard) = self.adapters.write() {
            if let Some(existing) = guard.iter_mut().find(|a| a.id() == adapter.id()) {
                *existing = adapter;
            } else {
                guard.push(adapter);
            }
        }
    }

    /// Look up the official install or login command for Magpie in-app setup.
    pub fn setup_command(&self, agent_id: &str, action: SetupAction) -> Result<String, RpcError> {
        let spec = KNOWN_CLI_AGENTS
            .iter()
            .find(|s| s.id == agent_id)
            .ok_or_else(|| {
                RpcError::new(ErrorCode::NotFound, format!("unknown agent '{agent_id}'"))
            })?;
        Ok(match action {
            SetupAction::Install => spec.install_hint.to_owned(),
            SetupAction::Login => spec.login_hint.to_owned(),
        })
    }
}

/// Stream a Magpie-style install or OAuth login command and emit structured `SetupEvent` frames.
pub fn run_setup_command_streaming(
    agent_id: String,
    action: SetupAction,
    command_str: String,
    emit: impl Fn(SetupEvent) + Send + Sync + 'static,
) {
    let emit = Arc::new(emit);
    emit(SetupEvent {
        agent_id: agent_id.clone(),
        action,
        stage: SetupStage::Running,
        line: format!("$ {command_str}"),
        auth_url: None,
        exit_code: None,
    });

    let child_res = Command::new("sh")
        .arg("-c")
        .arg(&command_str)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let mut child = match child_res {
        Ok(c) => c,
        Err(err) => {
            emit(SetupEvent {
                agent_id,
                action,
                stage: SetupStage::Failed,
                line: err.to_string(),
                auth_url: None,
                exit_code: Some(-1),
            });
            return;
        }
    };

    let stderr_thread = child.stderr.take().map(|stderr| {
        let emit_err = Arc::clone(&emit);
        let aid = agent_id.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let auth_url = extract_https_url(&line);
                emit_err(SetupEvent {
                    agent_id: aid.clone(),
                    action,
                    stage: SetupStage::Running,
                    line,
                    auth_url,
                    exit_code: None,
                });
            }
        })
    });

    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let auth_url = extract_https_url(&line);
            emit(SetupEvent {
                agent_id: agent_id.clone(),
                action,
                stage: SetupStage::Running,
                line,
                auth_url,
                exit_code: None,
            });
        }
    }

    if let Some(t) = stderr_thread {
        let _ = t.join();
    }

    match child.wait() {
        Ok(status) => {
            let code = status.code().unwrap_or(-1);
            emit(SetupEvent {
                agent_id,
                action,
                stage: if status.success() {
                    SetupStage::Succeeded
                } else {
                    SetupStage::Failed
                },
                line: if status.success() {
                    "Completed successfully.".to_owned()
                } else {
                    format!("Command exited with status {code}.")
                },
                auth_url: None,
                exit_code: Some(code),
            });
        }
        Err(err) => {
            emit(SetupEvent {
                agent_id,
                action,
                stage: SetupStage::Failed,
                line: err.to_string(),
                auth_url: None,
                exit_code: Some(-1),
            });
        }
    }
}

/// Extract an OAuth sign-in URL (`https://...`) from CLI output if present.
#[must_use]
pub fn extract_https_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']'))
        .unwrap_or(rest.len());
    let url = &rest[..end];
    (url.len() > "https://".len()).then(|| url.to_owned())
}

fn static_catalog(spec: &CliAgentSpec) -> Vec<ModelInfo> {
    spec.models
        .iter()
        .map(|m| ModelInfo {
            id: (*m).to_owned(),
            display_name: (*m).to_owned(),
            is_default: *m == spec.default_model,
            reasoning_efforts: spec
                .reasoning_efforts
                .iter()
                .map(|r| (*r).to_owned())
                .collect(),
            default_effort: spec.reasoning_efforts.first().map(|r| (*r).to_owned()),
            release_date: None,
        })
        .collect()
}

fn resolve_gateway_target_models(
    gw: &GatewayRuntime,
    target_id: &str,
    binding_default: Option<&str>,
) -> (String, Vec<String>, Option<String>) {
    if let Some(gid) = target_id.strip_prefix("route:") {
        let groups = gw.vault.list_routing_groups();
        if let Some(grp) = groups.into_iter().find(|g| g.id == gid) {
            let mut models = Vec::new();
            for m in &grp.members {
                if let Some(mm) = &m.model
                    && !mm.is_empty()
                    && !models.iter().any(|x| x == mm)
                {
                    models.push(mm.clone());
                } else if let Some((prov, _)) = gw.vault.get_provider(&m.provider_id) {
                    for pm in prov.models {
                        if !models.iter().any(|x| x == &pm) {
                            models.push(pm);
                        }
                    }
                }
            }
            let def = binding_default
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .or_else(|| models.first().cloned());
            return (grp.name, models, def);
        }
    }

    if let Some((prov, _)) = gw.vault.get_provider(target_id) {
        let mut models = prov.models.clone();
        if let Some(dm) = &prov.default_model
            && !dm.is_empty()
            && !models.iter().any(|x| x == dm)
        {
            models.insert(0, dm.clone());
        }
        let def = binding_default
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or(prov.default_model)
            .or_else(|| models.first().cloned());
        return (prov.name, models, def);
    }

    (
        target_id.to_owned(),
        Vec::new(),
        binding_default.map(ToOwned::to_owned),
    )
}

fn build_one_discovered_adapter(
    spec: &CliAgentSpec,
    live_cli_execution: bool,
    chunk_delay: Duration,
    probe_live_catalogs: bool,
    gateway: Option<Arc<GatewayRuntime>>,
) -> Arc<dyn AgentAdapter> {
    let binary_path = binary_in_path(spec.binary_name);
    let (availability, auth_source, version, diagnostics, model_catalog, auth_methods) =
        match &binary_path {
            Some(path) => {
                if probe_live_catalogs && live_cli_execution {
                    if let Some(outcome) = probe_cli_live(spec.id, path) {
                        let ver = outcome.version.or_else(|| probe_binary_version(path));
                        let methods: Vec<AuthMethodInfo> = if outcome.auth_methods.is_empty() {
                            default_auth_methods_for_agent(spec.id)
                        } else {
                            outcome.auth_methods
                        };
                        (
                            outcome.availability,
                            outcome.auth_source,
                            ver,
                            outcome.diagnostics,
                            outcome.models,
                            methods,
                        )
                    } else {
                        let ver = probe_binary_version(path);
                        let auth = detect_local_auth(spec.id);
                        let avail = if auth.is_some() {
                            AgentAvailability::Ready
                        } else {
                            AgentAvailability::NeedsAuth
                        };
                        (
                            avail,
                            auth,
                            ver,
                            None,
                            Vec::new(),
                            default_auth_methods_for_agent(spec.id),
                        )
                    }
                } else {
                    let ver = probe_binary_version(path);
                    let auth = detect_local_auth(spec.id);
                    let avail = if auth.is_some() {
                        AgentAvailability::Ready
                    } else {
                        AgentAvailability::NeedsAuth
                    };
                    let catalog = if live_cli_execution {
                        Vec::new()
                    } else {
                        static_catalog(spec)
                    };
                    (
                        avail,
                        auth,
                        ver,
                        None,
                        catalog,
                        default_auth_methods_for_agent(spec.id),
                    )
                }
            }
            None => (
                AgentAvailability::MissingCli,
                None,
                None,
                Some(format!("`{}` not found in PATH", spec.binary_name)),
                Vec::new(),
                default_auth_methods_for_agent(spec.id),
            ),
        };

    let (default_model, models, reasoning_efforts) = if !model_catalog.is_empty() {
        let def = model_catalog
            .iter()
            .find(|m| m.is_default)
            .or_else(|| model_catalog.first())
            .map(|m| m.id.clone());
        let ids = model_catalog
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>();
        let mut efforts = Vec::new();
        for m in &model_catalog {
            for e in &m.reasoning_efforts {
                if !efforts.iter().any(|x| x == e) {
                    efforts.push(e.clone());
                }
            }
        }
        (def, ids, efforts)
    } else if !live_cli_execution {
        (
            Some(spec.default_model.to_owned()),
            spec.models.iter().map(|m| (*m).to_owned()).collect(),
            spec.reasoning_efforts
                .iter()
                .map(|r| (*r).to_owned())
                .collect(),
        )
    } else {
        (None, Vec::new(), Vec::new())
    };

    let info = AgentInfo {
        id: spec.id.to_owned(),
        display_name: spec.display_name.to_owned(),
        binary_name: spec.binary_name.to_owned(),
        availability,
        version,
        auth_source,
        default_model,
        models,
        model_catalog,
        reasoning_efforts,
        auth_methods,
        active_binding: Some(AgentBinding::NativeOfficial),
        capabilities: spec.capabilities,
        install_hint: Some(spec.install_hint.to_owned()),
        login_hint: Some(spec.login_hint.to_owned()),
        diagnostics,
    };

    if live_cli_execution && let Some(path) = binary_path {
        Arc::new(CliStreamingAdapter::new(info, spec.dialect, path, gateway))
    } else {
        Arc::new(LocalStreamingAdapter::from_info(info, chunk_delay))
    }
}

fn build_discovered_adapters(
    live_cli_execution: bool,
    chunk_delay: Duration,
    probe_live_catalogs: bool,
    gateway: Option<Arc<GatewayRuntime>>,
) -> Vec<Arc<dyn AgentAdapter>> {
    let mut adapters: Vec<Arc<dyn AgentAdapter>> = if probe_live_catalogs && live_cli_execution {
        std::thread::scope(|s| {
            let handles: Vec<_> = KNOWN_CLI_AGENTS
                .iter()
                .map(|spec| {
                    let gw = gateway.clone();
                    s.spawn(move || {
                        build_one_discovered_adapter(
                            spec,
                            live_cli_execution,
                            chunk_delay,
                            probe_live_catalogs,
                            gw,
                        )
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        })
    } else {
        KNOWN_CLI_AGENTS
            .iter()
            .map(|spec| {
                build_one_discovered_adapter(
                    spec,
                    live_cli_execution,
                    chunk_delay,
                    probe_live_catalogs,
                    gateway.clone(),
                )
            })
            .collect()
    };

    adapters.push(Arc::new(LocalStreamingAdapter::studio_demo(chunk_delay)));
    adapters
}

fn detect_local_auth(agent_id: &str) -> Option<String> {
    let home = home_dir();
    match agent_id {
        "claude" => {
            if env::var_os("ANTHROPIC_API_KEY").is_some() {
                return Some("env:ANTHROPIC_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".claude/.credentials.json").is_file()
                    || h.join(".claude.json").is_file()
                    || h.join(".claude/settings.json").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "codex" => {
            if env::var_os("OPENAI_API_KEY").is_some() {
                return Some("env:OPENAI_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".codex/auth.json").is_file() || h.join(".codex/config.toml").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "agy" => {
            if env::var_os("GEMINI_API_KEY").is_some() {
                return Some("env:GEMINI_API_KEY".to_owned());
            }
            if let Some(h) = &home
                && (h.join(".gemini").is_dir() || h.join(".config/antigravity").is_dir())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        "dsh" => {
            if env::var_os("DEEPSEEK_API_KEY").is_some() {
                return Some("env:DEEPSEEK_API_KEY".to_owned());
            }
            home.filter(|h| h.join(".dsh").is_dir())
                .map(|_| "local_config".to_owned())
        }
        "kimi" => {
            if env::var_os("MOONSHOT_API_KEY").is_some() {
                return Some("env:MOONSHOT_API_KEY".to_owned());
            }
            home.filter(|h| {
                h.join(".kimi-code/credentials.json").is_file()
                    || h.join(".kimi-code/config.toml").is_file()
                    || h.join(".kimi").is_dir()
            })
            .map(|_| "oauth_local".to_owned())
        }
        "pi" => {
            if env::var_os("ANTHROPIC_API_KEY").is_some() || env::var_os("OPENAI_API_KEY").is_some()
            {
                return Some("env:api_key".to_owned());
            }
            home.filter(|h| h.join(".pi/agent/auth.json").is_file())
                .map(|_| "oauth_local".to_owned())
        }
        "opencode" => {
            if let Some(h) = &home
                && (h.join(".local/share/opencode/auth.json").is_file()
                    || h.join(".config/opencode/opencode.json").is_file())
            {
                return Some("oauth_local".to_owned());
            }
            None
        }
        _ => Some("local_cli".to_owned()),
    }
}

fn probe_binary_version(path: &Path) -> Option<String> {
    let out = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let first_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_owned();
    (!first_line.is_empty()).then_some(first_line)
}

fn binary_in_path(binary: &str) -> Option<PathBuf> {
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // Also check well-known user/Homebrew install locations (e.g. `~/.kimi-code/bin/kimi`,
    // `~/.local/bin`, `/opt/homebrew/bin`) when Legato launches outside an interactive login shell.
    if let Some(home) = home_dir() {
        for rel in [".kimi-code/bin", ".local/bin"] {
            let candidate = home.join(rel).join(binary);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for sys_dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let candidate = Path::new(sys_dir).join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_and_codex_jsonl_stream_events() {
        let claude_init = r#"{"type":"system","subtype":"init","session_id":"sess_claude_99"}"#;
        assert_eq!(
            parse_claude_stream_line(claude_init).session_id.as_deref(),
            Some("sess_claude_99")
        );

        let claude_delta =
            r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello "}}"#;
        assert_eq!(
            parse_claude_stream_line(claude_delta).text.as_deref(),
            Some("Hello ")
        );

        let codex_start = r#"{"type":"thread.started","thread_id":"thr_codex_42"}"#;
        assert_eq!(
            parse_codex_stream_line(codex_start).session_id.as_deref(),
            Some("thr_codex_42")
        );

        let codex_msg =
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"Fixed issue #2."}}"#;
        assert_eq!(
            parse_codex_stream_line(codex_msg).text.as_deref(),
            Some("Fixed issue #2.")
        );

        assert_eq!(
            extract_https_url("Open https://auth.example.com/login?code=123 in your browser"),
            Some("https://auth.example.com/login?code=123".to_owned())
        );
    }

    #[test]
    fn scoped_gateway_injection_covers_all_seven_harnesses_without_global_mutation()
    -> Result<(), &'static str> {
        let claude = build_scoped_gateway_injection(
            CliDialect::ClaudeCode,
            "claude",
            "http://127.0.0.1:41234/t/openrouter",
            "lgw_secret",
            Some("claude-sonnet-4-6"),
        );
        assert!(
            claude
                .env
                .iter()
                .any(|(k, v)| k == "ANTHROPIC_BASE_URL"
                    && v == "http://127.0.0.1:41234/t/openrouter")
        );
        assert!(
            claude
                .env
                .iter()
                .any(|(k, v)| k == "ANTHROPIC_AUTH_TOKEN" && v == "lgw_secret")
        );
        assert!(claude.prefix_args.is_empty());

        let codex = build_scoped_gateway_injection(
            CliDialect::Codex,
            "codex",
            "http://127.0.0.1:41234/t/route%3Apool",
            "lgw_secret",
            Some("gpt-5.4"),
        );
        assert!(
            codex
                .env
                .iter()
                .any(|(k, v)| k == "LEGATO_GATEWAY_TOKEN" && v == "lgw_secret")
        );
        assert!(codex.prefix_args.iter().any(|a| a.contains(
            "model_providers.legato.base_url=\"http://127.0.0.1:41234/t/route%3Apool/v1\""
        )));

        let agy = build_scoped_gateway_injection(
            CliDialect::GenericAcp,
            "agy",
            "http://127.0.0.1:41234/t/gemini-key",
            "lgw_secret",
            Some("gemini-2.5-pro"),
        );
        assert!(
            agy.env.iter().any(|(k, v)| k == "GOOGLE_GEMINI_BASE_URL"
                && v == "http://127.0.0.1:41234/t/gemini-key")
        );
        assert!(
            agy.env
                .iter()
                .any(|(k, v)| k == "GEMINI_API_KEY" && v == "lgw_secret")
        );
        assert!(agy.prefix_args.iter().any(|a| a == "--no-server"));
        assert!(agy.prefix_args.iter().any(|a| a.contains("modelProvider")));

        let kimi = build_scoped_gateway_injection(
            CliDialect::GenericAcp,
            "kimi",
            "http://127.0.0.1:41234/t/kimi-coding",
            "lgw_secret",
            Some("kimi-for-coding"),
        );
        let (env_key, filename, cfg) = kimi
            .scoped_config_env
            .as_ref()
            .ok_or("kimi scoped KIMI_CODE_HOME missing")?;
        assert_eq!(env_key, "KIMI_CODE_HOME");
        assert_eq!(filename, "config.toml");
        assert!(cfg.contains("base_url = \"http://127.0.0.1:41234/t/kimi-coding/v1\""));
        assert!(cfg.contains("model = \"kimi-for-coding\""));
        assert!(cfg.contains("protocol = \"openai\""));
        assert!(
            kimi.env
                .iter()
                .any(|(k, v)| k == "LEGATO_GATEWAY_TOKEN" && v == "lgw_secret")
        );
        assert!(!kimi.env.iter().any(|(k, _)| k == "KIMI_BASE_URL"));

        let opencode = build_scoped_gateway_injection(
            CliDialect::GenericAcp,
            "opencode",
            "http://127.0.0.1:41234/t/glm-coding",
            "lgw_secret",
            Some("glm-5.4"),
        );
        let oc_cfg = opencode
            .env
            .iter()
            .find(|(k, _)| k == "OPENCODE_CONFIG_CONTENT")
            .map(|(_, v)| v.as_str())
            .ok_or("OPENCODE_CONFIG_CONTENT missing")?;
        assert!(oc_cfg.contains("http://127.0.0.1:41234/t/glm-coding/v1"));
        assert!(oc_cfg.contains("legato/glm-5.4"));

        let pi = build_scoped_gateway_injection(
            CliDialect::GenericAcp,
            "pi",
            "http://127.0.0.1:41234/t/ollama",
            "lgw_secret",
            Some("qwen3-coder"),
        );
        let (pi_key, pi_file, pi_cfg) = pi
            .scoped_config_env
            .as_ref()
            .ok_or("pi scoped PI_CODING_AGENT_DIR missing")?;
        assert_eq!(pi_key, "PI_CODING_AGENT_DIR");
        assert_eq!(pi_file, "models.json");
        assert!(pi_cfg.contains("http://127.0.0.1:41234/t/ollama/v1"));
        assert!(pi_cfg.contains("qwen3-coder"));

        let dsh = build_scoped_gateway_injection(
            CliDialect::GenericAcp,
            "dsh",
            "http://127.0.0.1:41234/t/deepseek",
            "lgw_secret",
            Some("deepseek-reasoner"),
        );
        let (dsh_key, dsh_file, dsh_cfg) = dsh
            .scoped_config_env
            .as_ref()
            .ok_or("dsh scoped DSH_HOME missing")?;
        assert_eq!(dsh_key, "DSH_HOME");
        assert_eq!(dsh_file, "legato-gateway.yml");
        assert_eq!(dsh.scoped_file_flag.as_deref(), Some("--patch"));
        assert!(dsh_cfg.contains("baseURL: \"http://127.0.0.1:41234/t/deepseek/v1\""));
        assert!(dsh_cfg.contains("model: \"deepseek-reasoner\""));
        assert!(
            dsh.env.iter().any(|(k, v)| k == "DEEPSEEK_BASE_URL"
                && v == "http://127.0.0.1:41234/t/deepseek/v1")
        );
        Ok(())
    }

    #[test]
    fn kimi_non_secret_settings_copy_preserves_preferences_and_excludes_secrets()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let src = tmp.path().join("src_kimi");
        let dst = tmp.path().join("dst_kimi");
        std::fs::create_dir_all(src.join("prompts"))?;
        std::fs::create_dir_all(src.join("logs"))?;
        std::fs::create_dir_all(&dst)?;

        std::fs::write(src.join("tui.toml"), "theme = \"dark\"\n")?;
        std::fs::write(src.join("keybindings.json"), "{\"submit\":\"enter\"}")?;
        std::fs::write(src.join("prompts/review.md"), "# Review prompt\n")?;
        std::fs::write(src.join("config.toml"), "secret_provider = \"do-not-copy\"\n")?;
        std::fs::write(src.join("credentials.json"), "{\"token\":\"sk-secret\"}")?;
        std::fs::write(src.join("auth_state.json"), "{\"oauth\":\"sk-secret\"}")?;
        std::fs::write(src.join(".env"), "MOONSHOT_API_KEY=sk-secret\n")?;
        std::fs::write(src.join("logs/kimi.log"), "verbose log\n")?;

        copy_kimi_non_secret_user_settings(&src, &dst);

        assert_eq!(
            std::fs::read_to_string(dst.join("tui.toml"))?,
            "theme = \"dark\"\n"
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("keybindings.json"))?,
            "{\"submit\":\"enter\"}"
        );
        assert_eq!(
            std::fs::read_to_string(dst.join("prompts/review.md"))?,
            "# Review prompt\n"
        );
        assert!(!dst.join("config.toml").exists());
        assert!(!dst.join("credentials.json").exists());
        assert!(!dst.join("auth_state.json").exists());
        assert!(!dst.join(".env").exists());
        assert!(!dst.join("logs").exists());
        Ok(())
    }

    async fn spawn_mock_openai_upstream(
        expected_reply: &'static str,
    ) -> Result<
        (
            String,
            Arc<std::sync::Mutex<Vec<(String, String)>>>,
            tokio::task::JoinHandle<()>,
        ),
        Box<dyn std::error::Error>,
    > {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let hits: Arc<std::sync::Mutex<Vec<(String, String)>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let hits_clone = Arc::clone(&hits);

        let task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits_inner = Arc::clone(&hits_clone);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = sock.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse::<usize>().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let header_str = String::from_utf8_lossy(&buf[..end]).into_owned();
                    let path = header_str
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_owned();
                    let body_str = String::from_utf8_lossy(&buf[end..]).into_owned();
                    let req_json: serde_json::Value =
                        serde_json::from_str(&body_str).unwrap_or_else(|_| serde_json::json!({}));
                    let model = req_json["model"]
                        .as_str()
                        .unwrap_or("mock-model")
                        .to_owned();
                    let is_stream = req_json["stream"].as_bool().unwrap_or(false);
                    if let Ok(mut guard) = hits_inner.lock() {
                        guard.push((path, model.clone()));
                    }

                    if is_stream {
                        let c1 = serde_json::json!({
                            "id": "chatcmpl_mock",
                            "object": "chat.completion.chunk",
                            "created": 1_700_000_000,
                            "model": model,
                            "choices": [{"index": 0, "delta": {"role": "assistant", "content": expected_reply}, "finish_reason": serde_json::Value::Null}]
                        });
                        let c2 = serde_json::json!({
                            "id": "chatcmpl_mock",
                            "object": "chat.completion.chunk",
                            "created": 1_700_000_000,
                            "model": model,
                            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12}
                        });
                        let sse = format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            sse.len(),
                            sse
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else {
                        let body = serde_json::json!({
                            "id": "chatcmpl_mock",
                            "object": "chat.completion",
                            "created": 1_700_000_000,
                            "model": model,
                            "choices": [{"index": 0, "message": {"role": "assistant", "content": expected_reply}, "finish_reason": "stop"}],
                            "usage": {"prompt_tokens": 8, "completion_tokens": 4, "total_tokens": 12}
                        })
                        .to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                    let _ = sock.flush().await;
                });
            }
        });
        Ok((format!("http://127.0.0.1:{port}"), hits, task))
    }

    fn seed_global_sentinel_configs(home: &Path) -> Result<Vec<(PathBuf, String)>, std::io::Error> {
        let sentinels = vec![
            (
                home.join(".claude/settings.json"),
                "{\"sentinel\":\"claude\"}\n".to_owned(),
            ),
            (
                home.join(".codex/config.toml"),
                "model = \"sentinel-codex\"\n".to_owned(),
            ),
            (
                home.join(".gemini/antigravity-cli/settings.json"),
                "{\"sentinel\":\"agy\"}\n".to_owned(),
            ),
            (
                home.join(".kimi-code/config.toml"),
                "default_model = \"sentinel-kimi\"\n".to_owned(),
            ),
            (
                home.join(".kimi-code/tui.toml"),
                "theme = \"kimi-user-pref\"\n".to_owned(),
            ),
            (
                home.join(".kimi-code/credentials.json"),
                "{\"token\":\"sentinel-secret\"}\n".to_owned(),
            ),
            (
                home.join(".config/opencode/opencode.json"),
                "{\"sentinel\":\"opencode\"}\n".to_owned(),
            ),
            (
                home.join(".pi/agent/models.json"),
                "{\"sentinel\":\"pi\"}\n".to_owned(),
            ),
            (
                home.join(".dsh/config.yml"),
                "sentinel: dsh\n".to_owned(),
            ),
        ];
        for (path, content) in &sentinels {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, content)?;
        }
        Ok(sentinels)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn all_seven_harnesses_route_subprocess_requests_through_real_gateway_without_global_mutation()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;

        let (upstream_url, hits, mock_task) =
            spawn_mock_openai_upstream("LEGATO_GATEWAY_E2E_OK").await?;

        let tmp = tempfile::tempdir()?;
        let vault_dir = tmp.path().join("vault");
        let fake_home = tmp.path().join("fake_home");
        let work_dir = tmp.path().join("work");
        let bin_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&vault_dir)?;
        std::fs::create_dir_all(&fake_home)?;
        std::fs::create_dir_all(&work_dir)?;
        std::fs::create_dir_all(&bin_dir)?;

        let sentinels = seed_global_sentinel_configs(&fake_home)?;

        let vault = Arc::new(legato_gateway::ProviderVault::open(&vault_dir)?);
        vault.upsert_provider(
            legato_gateway::ProviderRecord {
                id: "mock-openai".to_owned(),
                name: "Mock Upstream".to_owned(),
                preset_id: Some("openai-compat".to_owned()),
                protocol: legato_gateway::WireProtocol::OpenAiChat,
                base_url: format!("{upstream_url}/v1"),
                enabled: true,
                models: vec!["mock-model-7".to_owned()],
                default_model: Some("mock-model-7".to_owned()),
                extra_headers: std::collections::HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-mock-upstream-key".to_owned()),
        )?;
        let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

        // Build one portable python3 harness-stub binary that implements each CLI's exact config
        // reader + wire protocol and hits the REAL Legato Gateway loopback endpoint!
        let stub_script = bin_dir.join("harness_stub.py");
        std::fs::write(
            &stub_script,
            r#"#!/usr/bin/env python3
import json, os, re, sys, urllib.request

harness = os.environ["STUB_HARNESS"]
args = sys.argv[1:]

def post(url, headers, payload):
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=10) as resp:
        return resp.read().decode("utf-8")

if harness == "claude":
    base = os.environ["ANTHROPIC_BASE_URL"]
    tok = os.environ["ANTHROPIC_AUTH_TOKEN"]
    assert os.environ.get("ANTHROPIC_API_KEY", "x") == "", "ANTHROPIC_API_KEY must be empty"
    raw = post(f"{base}/v1/messages", {"Authorization": f"Bearer {tok}"}, {
        "model": "mock-model-7",
        "max_tokens": 64,
        "messages": [{"role": "user", "content": "hi"}],
    })
    data = json.loads(raw)
    txt = data["content"][0]["text"]
    print(json.dumps({"type": "content_block_delta", "delta": {"type": "text_delta", "text": txt}}))

elif harness == "codex":
    base = None
    env_key = None
    for a in args:
        m = re.match(r'^model_providers\.legato\.base_url="(.+)"$', a)
        if m: base = m.group(1)
        m2 = re.match(r'^model_providers\.legato\.env_key="(.+)"$', a)
        if m2: env_key = m2.group(1)
    assert base and env_key, f"missing codex -c overrides: {args}"
    tok = os.environ[env_key]
    raw = post(f"{base}/responses", {"Authorization": f"Bearer {tok}"}, {
        "model": "mock-model-7",
        "input": "hi",
    })
    data = json.loads(raw)
    txt = data["output"][0]["content"][0]["text"]
    print(json.dumps({"type": "item.completed", "item": {"type": "agent_message", "text": txt}}))

elif harness == "agy":
    assert "--no-server" in args and "--settings" in args and "-p" in args, f"bad agy args: {args}"
    base = os.environ["GOOGLE_GEMINI_BASE_URL"]
    key = os.environ["GEMINI_API_KEY"]
    raw = post(
        f"{base}/v1beta/models/gemini-3.1-pro-preview:generateContent",
        {"x-goog-api-key": key},
        {"contents": [{"role": "user", "parts": [{"text": "hi"}]}]},
    )
    data = json.loads(raw)
    print(data["candidates"][0]["content"]["parts"][0]["text"])

elif harness == "kimi":
    khome = os.environ["KIMI_CODE_HOME"]
    assert os.path.isfile(os.path.join(khome, "tui.toml")), "non-secret tui.toml not copied"
    assert not os.path.exists(os.path.join(khome, "credentials.json")), "secret credentials leaked"
    cfg = open(os.path.join(khome, "config.toml")).read()
    assert 'protocol = "openai"' in cfg, "missing protocol = openai"
    base = re.search(r'^base_url\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    key_env = re.search(r'^api_key_env\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    model = re.search(r'^model\s*=\s*"([^"]+)"', cfg, re.M).group(1)
    raw = post(f"{base}/chat/completions", {"Authorization": f"Bearer {os.environ[key_env]}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "opencode":
    cfg = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    prov = cfg["provider"]["legato"]["options"]
    model = cfg["model"].split("/", 1)[1]
    raw = post(f"{prov['baseURL']}/chat/completions", {"Authorization": f"Bearer {prov['apiKey']}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "pi":
    pdir = os.environ["PI_CODING_AGENT_DIR"]
    cfg = json.loads(open(os.path.join(pdir, "models.json")).read())
    prov = cfg["providers"]["legato"]
    key_ref = prov["apiKey"]
    tok = os.environ[key_ref[1:]] if key_ref.startswith("$") else key_ref
    model = prov["models"][0]["id"]
    raw = post(f"{prov['baseUrl']}/chat/completions", {"Authorization": f"Bearer {tok}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])

elif harness == "dsh":
    assert "--profile" in args and "headless" in args and "--patch" in args, f"bad dsh args: {args}"
    patch_file = args[args.index("--patch") + 1]
    patch_txt = open(patch_file).read()
    base = re.search(r'baseURL:\s*"([^"]+)"', patch_txt).group(1)
    model = re.search(r'model:\s*"([^"]+)"', patch_txt).group(1)
    tok = os.environ["LEGATO_GATEWAY_TOKEN"]
    raw = post(f"{base}/chat/completions", {"Authorization": f"Bearer {tok}"}, {
        "model": model,
        "messages": [{"role": "user", "content": "hi"}],
    })
    print(json.loads(raw)["choices"][0]["message"]["content"])
else:
    sys.exit(2)
"#,
        )?;
        let mut perms = std::fs::metadata(&stub_script)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub_script, perms)?;

        let harnesses = [
            ("claude", CliDialect::ClaudeCode),
            ("codex", CliDialect::Codex),
            ("agy", CliDialect::GenericAcp),
            ("kimi", CliDialect::GenericAcp),
            ("opencode", CliDialect::GenericAcp),
            ("pi", CliDialect::GenericAcp),
            ("dsh", CliDialect::GenericAcp),
        ];

        for (agent_id, dialect) in harnesses {
            // Create a tiny per-harness executable wrapper that sets STUB_HARNESS without mutating parent env.
            let wrapper = bin_dir.join(format!("run_{agent_id}.sh"));
            std::fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexport STUB_HARNESS=\"{agent_id}\"\nexec \"{}\" \"$@\"\n",
                    stub_script.display()
                ),
            )?;
            let mut wperms = std::fs::metadata(&wrapper)?.permissions();
            wperms.set_mode(0o755);
            std::fs::set_permissions(&wrapper, wperms)?;

            let req = AdapterRunRequest {
                agent_id: agent_id.to_owned(),
                model: Some("mock-model-7".to_owned()),
                reasoning_effort: None,
                prompt: "Verify gateway routing".to_owned(),
                system_context: None,
                resume_session_id: None,
                isolation_mode: IsolationMode::ReadOnly,
                cwd: work_dir.clone(),
                role_label: "E2E".to_owned(),
                binding_override: Some(AgentGatewayBinding::LegatoGateway {
                    target_id: "mock-openai".to_owned(),
                    default_model: Some("mock-model-7".to_owned()),
                }),
                attention_ctx: None,
                mcp_injection: None,
            };

            let (tx, _rx) = mpsc::unbounded_channel();
            let gw_rt = Arc::clone(&gw_handle.runtime);
            let fh = fake_home.clone();
            let out = tokio::task::spawn_blocking(move || {
                execute_cli_subprocess_with_home(&wrapper, dialect, Some(&gw_rt), &req, &tx, Some(&fh))
            })
            .await??;

            assert!(
                out.full_text.contains("LEGATO_GATEWAY_E2E_OK"),
                "harness `{agent_id}` did not receive translated gateway response: {:?}",
                out.full_text
            );
        }

        // Verify ALL 7 harnesses hit the mock upstream with the exact resolved model `mock-model-7`!
        let recorded = hits.lock().map_err(|_| "lock poisoned")?.clone();
        assert_eq!(
            recorded.len(),
            7,
            "expected all 7 harnesses to hit mock upstream through Legato Gateway, got: {recorded:?}"
        );
        for (path, model) in &recorded {
            assert_eq!(path, "/v1/chat/completions");
            assert_eq!(model, "mock-model-7");
        }

        // Verify ZERO global config mutation in fake $HOME!
        for (path, expected_content) in &sentinels {
            let actual = std::fs::read_to_string(path)?;
            assert_eq!(
                &actual,
                expected_content,
                "global config file {} was mutated!",
                path.display()
            );
        }

        gw_handle.shutdown().await;
        mock_task.abort();
        Ok(())
    }

    /// Real-binary live E2E verification against ALL 7 installed CLIs on a developer Mac
    /// (`claude`, `codex`, `agy`, `kimi`, `opencode`, `pi`, `dsh`) routed through a REAL
    /// Legato Gateway instance to a mock OpenAI Chat upstream with an isolated fake `$HOME`.
    /// Run manually via:
    /// `cargo test -p legato-daemon live_all_seven_real_clis -- --ignored --nocapture`
    #[ignore]
    #[tokio::test]
    async fn live_all_seven_real_clis_route_through_legato_gateway_without_global_mutation()
    -> Result<(), Box<dyn std::error::Error>> {
        let (upstream_url, hits, mock_task) =
            spawn_mock_openai_upstream("LIVE_REAL_CLI_GATEWAY_OK").await?;

        let tmp = tempfile::tempdir()?;
        let vault_dir = tmp.path().join("vault");
        let fake_home = tmp.path().join("fake_home");
        let work_dir = tmp.path().join("work");
        std::fs::create_dir_all(&vault_dir)?;
        std::fs::create_dir_all(&fake_home)?;
        std::fs::create_dir_all(&work_dir)?;

        let sentinels = seed_global_sentinel_configs(&fake_home)?;

        let vault = Arc::new(legato_gateway::ProviderVault::open(&vault_dir)?);
        vault.upsert_provider(
            legato_gateway::ProviderRecord {
                id: "mock-live".to_owned(),
                name: "Mock Live Upstream".to_owned(),
                preset_id: Some("openai-compat".to_owned()),
                protocol: legato_gateway::WireProtocol::OpenAiChat,
                base_url: format!("{upstream_url}/v1"),
                enabled: true,
                models: vec!["mock-live-model".to_owned()],
                default_model: Some("mock-live-model".to_owned()),
                extra_headers: std::collections::HashMap::new(),
                created_at: 0,
                updated_at: 0,
            },
            Some("sk-mock-live-key".to_owned()),
        )?;
        let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

        let harnesses = [
            ("claude", "claude", CliDialect::ClaudeCode),
            ("codex", "codex", CliDialect::Codex),
            ("agy", "agy", CliDialect::GenericAcp),
            ("kimi", "kimi", CliDialect::GenericAcp),
            ("opencode", "opencode", CliDialect::GenericAcp),
            ("pi", "pi", CliDialect::GenericAcp),
            ("dsh", "dsh", CliDialect::GenericAcp),
        ];

        for (agent_id, bin_name, dialect) in harnesses {
            let bin = binary_in_path(bin_name)
                .ok_or_else(|| format!("CLI `{bin_name}` not installed in PATH"))?;
            let before_hits = hits.lock().map_err(|_| "lock")?.len();

            let req = AdapterRunRequest {
                agent_id: agent_id.to_owned(),
                model: Some("mock-live-model".to_owned()),
                reasoning_effort: None,
                prompt: "Reply with LIVE_REAL_CLI_GATEWAY_OK only.".to_owned(),
                system_context: None,
                resume_session_id: None,
                isolation_mode: IsolationMode::ReadOnly,
                cwd: work_dir.clone(),
                role_label: "LiveE2E".to_owned(),
                binding_override: Some(AgentGatewayBinding::LegatoGateway {
                    target_id: "mock-live".to_owned(),
                    default_model: Some("mock-live-model".to_owned()),
                }),
                attention_ctx: None,
                mcp_injection: None,
            };

            let (tx, _rx) = mpsc::unbounded_channel();
            let gw_rt = Arc::clone(&gw_handle.runtime);
            let fh = fake_home.clone();
            let out = tokio::time::timeout(
                Duration::from_secs(30),
                tokio::task::spawn_blocking(move || {
                    execute_cli_subprocess_with_home(&bin, dialect, Some(&gw_rt), &req, &tx, Some(&fh))
                }),
            )
            .await???;

            let after_hits = hits.lock().map_err(|_| "lock")?.len();
            assert!(
                after_hits > before_hits,
                "real CLI `{agent_id}` did not hit Legato Gateway upstream (stdout={:?}, stderr={:?})",
                out.full_text,
                out.stderr_diagnostics
            );
            assert!(
                out.full_text.contains("LIVE_REAL_CLI_GATEWAY_OK"),
                "real CLI `{agent_id}` output missing expected text: stdout={:?} stderr={:?}",
                out.full_text,
                out.stderr_diagnostics
            );
        }

        // Verify sentinel global config files were NEVER mutated by any of the 7 real CLIs!
        for (path, expected_content) in &sentinels {
            let actual = std::fs::read_to_string(path)?;
            assert_eq!(
                &actual,
                expected_content,
                "real CLI mutated global sentinel file {}!",
                path.display()
            );
        }

        gw_handle.shutdown().await;
        mock_task.abort();
        Ok(())
    }
}
