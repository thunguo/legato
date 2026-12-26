use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use legato_protocol::{
    AgentBinding, AgentInfo, CustomAcpHarnessSpec, IsolationMode, NativePermissionSelection,
    PermissionMode, PermissionRiskTier, RpcError,
};
use tokio::sync::{mpsc, watch};

use crate::infra::AttentionBus;
pub use crate::infra::harness_specs::CliDialect;
use crate::infra::runtime_contracts::McpRunInjection;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Interactive context supplied to bidirectional Harness protocol bridges so mid-run
/// permission requests and questions flow straight into the global Attention Bus / Inbox.
#[derive(Debug, Clone)]
pub struct BridgeAttentionContext {
    /// Set only by the agent node which owns this native session attempt.
    pub native_session_epoch: Option<i64>,
    pub run_epoch: Option<i64>,
    pub attempt_count: Option<u32>,
    pub attention: Arc<AttentionBus>,
    pub workspace_id: String,
    pub workspace_name: String,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: String,
    pub node_id: String,
    pub agent_id: String,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub original_input: String,
    pub permission_mode: PermissionMode,
    pub native_permission: Option<NativePermissionSelection>,
    pub permission_risk_tier: PermissionRiskTier,
    pub smart_risk_assist: bool,
    pub cancel_rx: watch::Receiver<bool>,
    pub steer_rx: Option<Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>>>,
    /// Shared flag flipped to `true` while a protocol bridge is actively compacting context
    /// so `RunEngine::steer_run` returns `SteerOutcome::QueuedBecauseCompacting` without racing.
    pub compacting: Option<Arc<AtomicBool>>,
    /// Optional custom ACP specification when running a user-registered `acp-*` harness.
    pub custom_acp_spec: Option<CustomAcpHarnessSpec>,
}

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
    pub binding_override: Option<AgentBinding>,
    /// Optional interactive Attention Bus context for live bidirectional protocol bridges.
    pub attention_ctx: Option<BridgeAttentionContext>,
    /// Optional process-scoped Legato MCP Hub injection carried across failover handoffs.
    pub mcp_injection: Option<McpRunInjection>,
    /// Optional explicit native Harness permission selection (persisted per workspace/worktree or per-turn).
    pub native_permission: Option<NativePermissionSelection>,
    /// Per-process `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` toggle when `ClaudeNativeMemoryMode::StrictDisable` is set.
    pub disable_claude_auto_memory: bool,
}

#[derive(Debug, Clone)]
pub struct AdapterRunOutput {
    pub full_text: String,
    pub native_session_id: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub stderr_diagnostics: Option<String>,
    /// Optional live ACP `modes.availableModes` discovered during `session/new` so `AgentRegistry`
    /// caches them with zero extra subprocess probes.
    pub discovered_acp_modes: Option<(
        Vec<crate::infra::harness_permissions::DiscoveredAcpMode>,
        Option<String>,
    )>,
}

pub trait AgentAdapter: Send + Sync + std::fmt::Debug {
    fn id(&self) -> &str;
    fn info(&self) -> AgentInfo;
    /// Whether this adapter can run an isolated read-only bypass query (for Inbox follow-up asks)
    /// without disturbing any in-flight interactive process or mutating native sessions.
    fn supports_read_only_bypass(&self) -> bool {
        true
    }
    fn run_streaming(
        &self,
        req: AdapterRunRequest,
        chunks: mpsc::UnboundedSender<String>,
    ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>>;
}
