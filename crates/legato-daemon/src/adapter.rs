use std::env;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use legato_protocol::{AgentAvailability, AgentCapabilities, AgentInfo, ErrorCode, RpcError};
use tokio::sync::mpsc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone)]
pub struct AdapterRunRequest {
    pub agent_id: String,
    pub model: Option<String>,
    pub prompt: String,
    pub system_context: Option<String>,
    pub cwd: PathBuf,
    pub role_label: String,
}

#[derive(Debug, Clone)]
pub struct AdapterRunOutput {
    pub full_text: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

/// Unified asynchronous adapter contract for external CLI agents and local mock adapters.
pub trait AgentAdapter: Send + Sync + std::fmt::Debug {
    fn id(&self) -> &str;
    fn info(&self) -> AgentInfo;
    fn run_streaming(
        &self,
        req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>>;
}

#[derive(Debug, Clone)]
struct CliAgentSpec {
    id: &'static str,
    display_name: &'static str,
    binary_name: &'static str,
    default_model: &'static str,
    models: &'static [&'static str],
    capabilities: AgentCapabilities,
    install_hint: &'static str,
    login_hint: &'static str,
}

const KNOWN_CLI_AGENTS: &[CliAgentSpec] = &[
    CliAgentSpec {
        id: "claude",
        display_name: "Claude Code",
        binary_name: "claude",
        default_model: "claude-sonnet-4-6",
        models: &["claude-sonnet-4-6", "claude-opus-4-6", "claude-haiku-4-5"],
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
        default_model: "gpt-5.3-codex",
        models: &["gpt-5.3-codex", "gpt-5.2", "o4-mini"],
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
        default_model: "gemini-2.5-pro",
        models: &["gemini-2.5-pro", "gemini-2.5-flash"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: true,
            cost_reporting: false,
        },
        install_hint: "Install Antigravity CLI and ensure `agy` is in PATH",
        login_hint: "agy auth login",
    },
    CliAgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        binary_name: "opencode",
        default_model: "default",
        models: &["default"],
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
        default_model: "kimi-k2",
        models: &["kimi-k2"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: false,
            vision: true,
            cost_reporting: false,
        },
        install_hint: "uv tool install kimi-cli",
        login_hint: "kimi login",
    },
    CliAgentSpec {
        id: "dsh",
        display_name: "DeepSeek CLI",
        binary_name: "dsh",
        default_model: "deepseek-reasoner",
        models: &["deepseek-reasoner", "deepseek-chat"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: false,
            tool_permissions: false,
            structured_diff: false,
            vision: false,
            cost_reporting: false,
        },
        install_hint: "Install `dsh` CLI into PATH",
        login_hint: "Set DEEPSEEK_API_KEY in environment",
    },
    CliAgentSpec {
        id: "pi",
        display_name: "Pi Agent",
        binary_name: "pi",
        default_model: "default",
        models: &["default"],
        capabilities: AgentCapabilities {
            streaming: true,
            native_session_resume: true,
            tool_permissions: true,
            structured_diff: true,
            vision: false,
            cost_reporting: false,
        },
        install_hint: "npm install -g @mariozechner/pi-coding-agent",
        login_hint: "pi login",
    },
];

/// Deterministic local streaming adapter used for M0 end-to-end verification and
/// zero-CLI-wall Studio onboarding before external CLIs are configured.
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
                default_model: Some("studio-v2-preview".to_owned()),
                models: vec!["studio-v2-preview".to_owned()],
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
            },
            chunk_delay,
        }
    }

    #[must_use]
    fn from_cli_spec(
        spec: &CliAgentSpec,
        availability: AgentAvailability,
        chunk_delay: Duration,
    ) -> Self {
        Self {
            info: AgentInfo {
                id: spec.id.to_owned(),
                display_name: spec.display_name.to_owned(),
                binary_name: spec.binary_name.to_owned(),
                availability,
                version: None,
                default_model: Some(spec.default_model.to_owned()),
                models: spec.models.iter().map(|m| (*m).to_owned()).collect(),
                capabilities: spec.capabilities,
                install_hint: Some(spec.install_hint.to_owned()),
                login_hint: Some(spec.login_hint.to_owned()),
            },
            chunk_delay,
        }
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
        let model = req
            .model
            .clone()
            .or_else(|| self.info.default_model.clone())
            .unwrap_or_else(|| "default".to_owned());
        let delay = self.chunk_delay;

        Box::pin(async move {
            let prompt_preview: String = req.prompt.chars().take(120).collect();
            let segments = vec![
                format!("### {display_name} (`{model}`)\n\n"),
                format!("**Role**: {}\n\n", req.role_label),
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

            Ok(AdapterRunOutput {
                full_text,
                tokens_in,
                tokens_out,
            })
        })
    }
}

/// Registry holding discovered CLI adapters plus the built-in Studio Demo adapter.
#[derive(Debug)]
pub struct AgentRegistry {
    adapters: Vec<Arc<dyn AgentAdapter>>,
    allow_mock_fallback: bool,
}

impl AgentRegistry {
    /// Discover installed agent CLIs via `PATH` without blocking on subprocesses.
    #[must_use]
    pub fn discover(allow_mock_fallback: bool, chunk_delay: Duration) -> Self {
        let mut adapters: Vec<Arc<dyn AgentAdapter>> = Vec::new();
        for spec in KNOWN_CLI_AGENTS {
            let availability = if binary_in_path(spec.binary_name).is_some() {
                AgentAvailability::Ready
            } else {
                AgentAvailability::MissingCli
            };
            adapters.push(Arc::new(LocalStreamingAdapter::from_cli_spec(
                spec,
                availability,
                chunk_delay,
            )));
        }
        adapters.push(Arc::new(LocalStreamingAdapter::studio_demo(chunk_delay)));
        Self {
            adapters,
            allow_mock_fallback,
        }
    }

    #[must_use]
    pub fn list(&self) -> Vec<AgentInfo> {
        self.adapters.iter().map(|a| a.info()).collect()
    }

    #[must_use]
    pub fn count_ready(&self) -> usize {
        self.adapters
            .iter()
            .filter(|a| {
                matches!(
                    a.info().availability,
                    AgentAvailability::Ready | AgentAvailability::Mock
                )
            })
            .count()
    }

    pub fn resolve(&self, agent_id: &str) -> Result<Arc<dyn AgentAdapter>, RpcError> {
        if let Some(adapter) = self.adapters.iter().find(|a| a.id() == agent_id) {
            let avail = adapter.info().availability;
            if matches!(avail, AgentAvailability::Ready | AgentAvailability::Mock)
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
            && let Some(demo) = self.adapters.iter().find(|a| a.id() == "legato-demo")
        {
            return Ok(Arc::clone(demo));
        }
        Err(RpcError::new(
            ErrorCode::AgentUnavailable,
            format!("unknown agent '{agent_id}'"),
        ))
    }
}

fn binary_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    path.is_file()
}
