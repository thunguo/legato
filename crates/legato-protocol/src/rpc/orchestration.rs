use std::collections::BTreeMap;

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AgentAuthEvent, AgentBinding, AgentInfo, AutoRoutingConfig, BillingKind, BudgetIncident,
    BudgetPolicy, BudgetScope, BudgetSummary, CustomAcpHarnessSpec, DoctorReport,
    GatewayWireProtocol, IsolationMode, LocalEngineInfo, ProviderConfigView, ProviderHealthInfo,
    ProviderPresetInfo, RateLimitHold, ResourceGuardSnapshot, RoutingGroupInfo, RoutingMemberInfo,
    RoutingStrategy, SetupAction, SlotCooldownInfo,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentListResult {
    pub agents: Vec<AgentInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentSetupParams {
    pub agent_id: String,
    pub action: SetupAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentSetupResult {
    pub started: bool,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderPresetsResult {
    pub presets: Vec<ProviderPresetInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderListResult {
    pub providers: Vec<ProviderConfigView>,
    pub health: Vec<ProviderHealthInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub protocol: GatewayWireProtocol,
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderTestParams {
    #[serde(default)]
    pub id: Option<String>,
    pub protocol: GatewayWireProtocol,
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub extra_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProviderResetHealthParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingListResult {
    pub groups: Vec<RoutingGroupInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMemberInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoutingDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentBindingEntry {
    pub agent_id: String,
    pub binding: AgentBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentBindingsResult {
    pub bindings: Vec<AgentBindingEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentBindingSetParams {
    pub agent_id: String,
    pub binding: AgentBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentCliSyncParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentCliSyncResult {
    pub synced: bool,
    pub backup_path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentAuthStartParams {
    pub agent_id: String,
    pub method_id: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentAuthStartResult {
    pub started: bool,
    pub event: AgentAuthEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentAuthCancelParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AgentAuthCancelResult {
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyStartParams {
    pub agent_id: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyStartResult {
    pub session_id: String,
    pub agent_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyWriteParams {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyResizeParams {
    pub session_id: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyCloseParams {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SetupPtyAckResult {
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRoutingGetResult {
    pub config: AutoRoutingConfig,
    pub cooldowns: Vec<SlotCooldownInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRoutingSetParams {
    pub config: AutoRoutingConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRoutingPreviewParams {
    pub prompt: String,
    #[serde(default)]
    pub isolation_mode: Option<IsolationMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AutoRoutingResetCooldownParams {
    #[serde(default)]
    pub slot_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LocalEnginesResult {
    pub engines: Vec<LocalEngineInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CustomAcpListResult {
    pub harnesses: Vec<CustomAcpHarnessSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CustomAcpUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub display_name: String,
    pub binary: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub reads_agents_md_natively: bool,
    #[serde(default = "default_custom_acp_enabled")]
    pub enabled: bool,
}

const fn default_custom_acp_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CustomAcpDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CustomAcpDeleteResult {
    pub deleted: bool,
}

// ---------------------------------------------------------------------------
// Wave 3 Governance RPCs: Budget Guardrails, Resource Guard, Rate-Limit Holds & Doctor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: BudgetScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    pub label: String,
    pub billing_kind: BillingKind,
    pub monthly_limit_cents: u64,
    #[serde(default = "default_soft_warn_pct")]
    pub soft_warn_pct: u8,
    #[serde(default = "default_hard_stop_pct")]
    pub hard_stop_pct: u8,
    #[serde(default = "default_custom_acp_enabled")]
    pub enabled: bool,
}

const fn default_soft_warn_pct() -> u8 {
    80
}

const fn default_hard_stop_pct() -> u8 {
    100
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetOverrideParams {
    pub incident_id: String,
    pub extra_cents: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetOverrideResult {
    pub incident: BudgetIncident,
    pub summary: BudgetSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RateLimitHoldsResult {
    pub holds: Vec<RateLimitHold>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct DoctorParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GovernanceStatusResult {
    pub budget: BudgetSummary,
    pub resources: ResourceGuardSnapshot,
    pub doctor: DoctorReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct BudgetPolicyListResult {
    pub policies: Vec<BudgetPolicy>,
}
