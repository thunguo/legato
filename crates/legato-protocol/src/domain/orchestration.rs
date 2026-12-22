use std::collections::BTreeMap;

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use super::workspace::{HarnessPermissionSchema, NativePermissionSelection};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AgentAvailability {
    Ready,
    MissingCli,
    NeedsAuth,
    #[default]
    Unknown,
    Mock,
}

/// Explicitly declared adapter capabilities truth table so UI degrades cleanly
/// without any hardcoded per-harness conditionals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct AgentCapabilities {
    pub streaming: bool,
    pub native_session_resume: bool,
    pub tool_permissions: bool,
    pub structured_diff: bool,
    pub vision: bool,
    pub cost_reporting: bool,
    #[serde(default)]
    pub live_steer: bool,
    #[serde(default)]
    pub mid_session_mode_switch: bool,
    #[serde(default)]
    pub inline_approval_note: bool,
    #[serde(default)]
    pub strict_mcp_isolation: bool,
    #[serde(default)]
    pub mcp_list_changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_limitation_note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SetupAction {
    Install,
    Login,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SetupStage {
    Running,
    Succeeded,
    Failed,
}

/// Streaming setup progress for Magpie-style in-app CLI install and OAuth login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupEvent {
    pub agent_id: String,
    pub action: SetupAction,
    pub stage: SetupStage,
    pub line: String,
    pub auth_url: Option<String>,
    pub exit_code: Option<i32>,
}

/// One dynamically discovered model offered by a local CLI agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ModelInfo {
    pub id: String,
    pub display_name: String,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    #[serde(default)]
    pub default_effort: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethodKind {
    OauthBrowser,
    DeviceCode,
    ApiKey,
    InteractivePty,
}

/// One structured authentication method advertised by a CLI (ACP `authMethods`, Codex login, Claude auth).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub kind: AuthMethodKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum GatewayWireProtocol {
    Anthropic,
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealthState {
    Healthy,
    CoolingDown,
    CircuitOpen,
    AuthInvalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    #[default]
    PriorityOrder,
    RoundRobin,
    LeastLatency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderPresetInfo {
    pub id: String,
    pub name: String,
    pub protocol: GatewayWireProtocol,
    pub base_url: String,
    pub default_models: Vec<String>,
    pub docs_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderConfigView {
    pub id: String,
    pub name: String,
    pub preset_id: Option<String>,
    pub protocol: GatewayWireProtocol,
    pub base_url: String,
    pub enabled: bool,
    pub has_api_key: bool,
    pub api_key_masked: Option<String>,
    pub models: Vec<String>,
    pub default_model: Option<String>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderHealthInfo {
    pub provider_id: String,
    pub host: String,
    pub state: ProviderHealthState,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub ewma_ttfb_ms: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingMemberInfo {
    pub provider_id: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingGroupInfo {
    pub id: String,
    pub name: String,
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMemberInfo>,
}

/// Zero-pollution per-agent execution source inside Legato.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum AgentBinding {
    #[default]
    NativeOfficial,
    LegatoGateway {
        target_id: String,
        #[serde(default)]
        default_model: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GatewayStatus {
    pub running: bool,
    pub listen_url: String,
    pub port: u16,
    pub provider_count: usize,
    pub enabled_provider_count: usize,
    pub routing_group_count: usize,
    pub health: Vec<ProviderHealthInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AgentAuthStage {
    Starting,
    AwaitingBrowser,
    AwaitingDeviceCode,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

/// Real-time structured authentication progress event pushed from `legatod`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentAuthEvent {
    pub agent_id: String,
    pub method_id: String,
    pub stage: AgentAuthStage,
    pub message: String,
    pub auth_url: Option<String>,
    pub device_code: Option<String>,
    pub verification_uri: Option<String>,
}

/// Real-time raw terminal chunk from an embedded setup/login mini-PTY session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyOutputEvent {
    pub session_id: String,
    pub agent_id: String,
    pub chunk: String,
    pub exited: bool,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentInfo {
    pub id: String,
    pub display_name: String,
    pub binary_name: String,
    pub availability: AgentAvailability,
    pub version: Option<String>,
    pub auth_source: Option<String>,
    pub default_model: Option<String>,
    pub models: Vec<String>,
    #[serde(default)]
    pub model_catalog: Vec<ModelInfo>,
    pub reasoning_efforts: Vec<String>,
    #[serde(default)]
    pub auth_methods: Vec<AuthMethodInfo>,
    #[serde(default)]
    pub active_binding: Option<AgentBinding>,
    pub capabilities: AgentCapabilities,
    #[serde(default)]
    pub permission_schema: HarnessPermissionSchema,
    pub install_hint: Option<String>,
    pub login_hint: Option<String>,
    pub diagnostics: Option<String>,
}

/// Policy controlling automatic vs confirmation-gated cross-subscription failover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum FailoverPolicyMode {
    #[default]
    SmartTiered,
    AlwaysAuto,
    ManualOnly,
}

/// Structured execution failure classification for CLI harnesses and official subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionFailureKind {
    QuotaExhausted,
    RateLimited,
    AuthRequired,
    Unavailable,
    Other,
}

/// Unified execution slot pairing a harness (`agent_id`) with its compute source
/// (official subscription or a specific Legato Gateway provider / routing pool).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ExecutionSlot {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    pub agent_id: String,
    pub binding: AgentBinding,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_slot_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_permission: Option<NativePermissionSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_risk_assist: Option<bool>,
}

const fn default_slot_enabled() -> bool {
    true
}

/// Prompt/access auto-routing rule mapping matching tasks to a target `ExecutionSlot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRouteRule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub access_filter: Option<String>,
    pub target: ExecutionSlot,
    #[serde(default = "default_slot_enabled")]
    pub enabled: bool,
}

/// Unified daemon-persisted Auto-Routing + Cross-Subscription Failover configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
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

/// Live cooldown snapshot for one execution slot (`agent_id::native_official` or `agent_id::gateway::<target>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SlotCooldownInfo {
    pub slot_key: String,
    pub state: ProviderHealthState,
    pub failure_kind: Option<ExecutionFailureKind>,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
}

/// Live localhost probe result for Ollama / LM Studio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LocalEngineInfo {
    pub preset_id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: GatewayWireProtocol,
    pub running: bool,
    pub latency_ms: u64,
    pub models: Vec<String>,
}

/// Result of resolving an `"auto"` run against rules, default slot, and live cooldowns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRouteDecision {
    pub slot: ExecutionSlot,
    pub reason: String,
    pub matched_rule_name: Option<String>,
    pub skipped_cooling_slots: Vec<String>,
    pub fallback_chain: Vec<ExecutionSlot>,
}

// ---------------------------------------------------------------------------
// Wave 3 Governance Domain: Two-Tier Budgets, Rate-Limit Holds, Resource Guard & Doctor
// ---------------------------------------------------------------------------

/// Strictly distinguishes included OAuth subscriptions (telemetry only, NEVER monetary stop)
/// from metered API billing (80% soft warn / 100% hard stop with human override).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum BillingKind {
    #[default]
    MeteredApi,
    SubscriptionIncluded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum BudgetScope {
    #[default]
    Global,
    Workspace,
    Provider,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum BudgetSeverity {
    SoftWarn,
    HardStop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetPolicy {
    pub id: String,
    pub scope: BudgetScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    pub label: String,
    pub billing_kind: BillingKind,
    pub monthly_limit_cents: u64,
    pub soft_warn_pct: u8,
    pub hard_stop_pct: u8,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetIncident {
    pub id: String,
    pub policy_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    pub severity: BudgetSeverity,
    pub spent_cents: u64,
    pub limit_cents: u64,
    #[serde(default)]
    pub override_cents: u64,
    pub resolved: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct BudgetSummary {
    pub total_metered_spent_cents: u64,
    pub total_subscription_tokens: u64,
    #[serde(default)]
    pub policies: Vec<BudgetPolicy>,
    #[serde(default)]
    pub active_incidents: Vec<BudgetIncident>,
}

/// Account-scoped rate-limit hold separating shared quota exhaustion from transient errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RateLimitHold {
    pub slot_key: String,
    #[serde(default)]
    pub provider_id: Option<String>,
    pub reason: String,
    pub account_scoped: bool,
    pub reset_at_ms: i64,
    #[serde(default)]
    pub held_run_ids: Vec<String>,
}

/// Daemon-wide cap and the maximum share any single workspace can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ConcurrencyLimits {
    pub global_limit: u32,
    pub workspace_limit: u32,
}

/// Real-time concurrency semaphore, 2s process-tree RSS guard, and sleep-prevention status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct ResourceGuardSnapshot {
    pub global_running: u32,
    pub global_limit: u32,
    pub workspace_limit: u32,
    pub process_tree_rss_mb: u64,
    pub rss_limit_mb: u64,
    #[serde(default)]
    pub rss_paused_runs: Vec<String>,
    pub caffeinate_active: bool,
    #[serde(default)]
    pub active_holds: Vec<RateLimitHold>,
}

/// Honest diagnostic triad preventing "unmeasured" checks from masquerading as "0 errors".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiagnosticMeasurement {
    pub measured: bool,
    pub n_considered: u32,
    #[serde(default)]
    pub why_unmeasured: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DoctorCheckItem {
    pub id: String,
    pub category: String,
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub detail: Option<String>,
    pub measurement: DiagnosticMeasurement,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PathShadowWarning {
    pub binary: String,
    pub resolved_path: String,
    #[serde(default)]
    pub shadowed_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DoctorReport {
    pub daemon_version: String,
    pub uptime_secs: u64,
    #[serde(default)]
    pub checks: Vec<DoctorCheckItem>,
    #[serde(default)]
    pub path_shadows: Vec<PathShadowWarning>,
}

fn default_offer_epoch_one() -> i64 {
    1
}

/// Server push event emitted when SmartTiered (mid-write) or ManualOnly pauses a failed run
/// and offers a 1-click Live Context Spine handoff to the next healthy slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct FailoverOfferEvent {
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    #[serde(default = "default_offer_epoch_one")]
    pub attempt_epoch: i64,
    pub from_slot: ExecutionSlot,
    pub suggested_slot: ExecutionSlot,
    pub failure_kind: ExecutionFailureKind,
    pub reason: String,
    pub changed_files_count: usize,
    pub prompt: String,
    pub created_at: i64,
}
