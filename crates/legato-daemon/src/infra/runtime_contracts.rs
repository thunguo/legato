use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use legato_protocol::{
    ActionSurface, McpTransportKind, PermissionMode, PermissionRiskTier, RpcError,
    SubRunDelegateMode, SubRunDelegateRecord,
};
use tokio::sync::Mutex;

/// Shared thread/run-scoped `(server_id, tool_name)` approval grants carried across failover.
pub type ToolGrantSet = Arc<Mutex<HashSet<(String, String)>>>;

/// Direct-mode MCP server descriptor (used only as explicit per-server exception when
/// `direct_mode == true`; secrets are resolved strictly for this single process injection).
#[derive(Debug, Clone)]
pub struct DirectMcpSpec {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub transport: McpTransportKind,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// Process-scoped MCP injection descriptor attached to a single `AdapterRunRequest`.
#[derive(Debug, Clone)]
pub struct McpRunInjection {
    pub run_token: String,
    pub hub_server_name: String,
    pub hub_command: String,
    pub hub_args: Vec<String>,
    pub direct_servers: Vec<DirectMcpSpec>,
    pub strict_mode: bool,
    pub deduped_native_names: Vec<String>,
    /// Compact progressive-disclosure Skills system prompt + explicitly activated `$skill` / `@mcp:` sections.
    pub skill_prompt_section: Option<String>,
    /// Visible server summaries only when progressive tool discovery is active.
    pub progressive_catalog: Option<String>,
    /// Hint only. McpHub rechecks both settings on every invocation.
    pub code_mode_enabled: bool,
    /// Skill slugs explicitly activated by `$skill` directives in the user's prompt.
    pub activated_skills: Vec<String>,
    /// MCP server slugs/names explicitly prioritized by `@mcp:` directives in the user's prompt.
    pub prioritized_mcps: Vec<String>,
}

/// Metadata passed by `RunEngine` when registering an active run with the Capability Hub.
#[derive(Debug, Clone)]
pub struct RunMcpRegistration {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workspace_root: PathBuf,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: String,
    pub node_id: String,
    pub agent_id: String,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub original_input: String,
    pub gateway_target_id: Option<String>,
    pub gateway_model: Option<String>,
    pub socket_path: PathBuf,
    pub hub_binary_override: Option<PathBuf>,
    pub user_home_override: Option<PathBuf>,
    /// Optional carried-over session grants from a previous slot during failover handoff.
    pub carry_over_grants: Option<ToolGrantSet>,
}

/// Request issued by `L3 capabilities::mcp::McpHub` (`legato_delegate` tool) and executed
/// by `L1 execution::engine::RunEngine` via L0 dependency inversion (zero L3->L1 import cycle!).
#[derive(Debug, Clone)]
pub struct SubRunDelegateRequest {
    pub parent_run_id: String,
    pub thread_id: String,
    pub workspace_id: String,
    pub workspace_root: PathBuf,
    pub agent_id: String,
    pub model: Option<String>,
    pub mode: SubRunDelegateMode,
    pub prompt: String,
    pub parent_depth: u8,
    pub parent_permission_mode: PermissionMode,
    pub requested_permission_mode: Option<PermissionMode>,
    pub parent_risk_tier: PermissionRiskTier,
    pub requested_risk_tier: Option<PermissionRiskTier>,
}

/// Decoupled in-turn cross-harness sub-run delegation bridge.
///
/// - Defined in L0 `infra/runtime_contracts.rs`
/// - Implemented in L1 `execution/engine/` on `RunEngine`
/// - Held as `OnceLock<Weak<dyn SubRunDelegateBridge>>` in L3 `capabilities/mcp/McpHub`
/// - Wired once in L4 `app/context.rs` via `Arc::downgrade(&run_engine)` (zero `Arc` leak cycle!)
pub trait SubRunDelegateBridge: Send + Sync + std::fmt::Debug {
    fn spawn_delegated_subrun(
        &self,
        req: SubRunDelegateRequest,
    ) -> Pin<Box<dyn Future<Output = Result<SubRunDelegateRecord, RpcError>> + Send + '_>>;
}

/// Decoupled capability-injection bridge invoked by `execution::engine::RunEngine` so the
/// execution layer has zero direct compile-time dependency on `capabilities::mcp::McpHub`.
pub trait RunCapabilityBridge: Send + Sync + std::fmt::Debug {
    fn prepare_run_injection(
        &self,
        reg: RunMcpRegistration,
    ) -> Pin<Box<dyn Future<Output = McpRunInjection> + Send + '_>>;

    fn set_run_governance(
        &self,
        _run_token: &str,
        _permission_mode: PermissionMode,
        _risk_tier: PermissionRiskTier,
        _action_surface: ActionSurface,
        _subrun_depth: u8,
        _attempt_epoch: i64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }

    fn grants_for_run(
        &self,
        run_token: &str,
    ) -> Pin<Box<dyn Future<Output = Option<ToolGrantSet>> + Send + '_>>;

    fn release_run_session(&self, run_token: &str)
    -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}
