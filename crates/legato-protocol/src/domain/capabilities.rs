use std::collections::BTreeMap;

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    #[default]
    Stdio,
    StreamableHttp,
    Sse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpInstancePolicy {
    Global,
    #[default]
    Workspace,
    PerRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpApprovalPolicy {
    #[default]
    Auto,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpCapabilityScope {
    #[default]
    Global,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpSourceKind {
    #[default]
    Manual,
    PastedJson,
    Imported,
    ProjectFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpOAuthStatus {
    #[default]
    None,
    Unauthorized,
    Authorizing,
    Authorized,
    Expired,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpHealthStatus {
    #[default]
    Idle,
    Connecting,
    Ready,
    Degraded,
    Error,
    NeedsConfirmation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySyncState {
    #[default]
    LegatoOnly,
    NativeOnly,
    BothSynced,
    BothDiverged,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct McpOAuthConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub authorization_url: Option<String>,
    #[serde(default)]
    pub token_url: Option<String>,
    #[serde(default)]
    pub revocation_url: Option<String>,
    #[serde(default)]
    pub registration_url: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub redirect_port: Option<u16>,
    #[serde(default)]
    pub has_client_secret: bool,
}

/// Progressive MCP tool discovery mode controlling how `McpHub` advertises upstream tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum McpToolDiscoveryMode {
    #[default]
    Auto,
    Progressive,
    Eager,
}

/// Persisted global MCP progressive discovery configuration (`Auto` threshold defaults to 20).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpDiscoveryConfig {
    #[serde(default)]
    pub mode: McpToolDiscoveryMode,
    #[serde(default = "default_progressive_threshold")]
    pub progressive_threshold: u32,
    /// The master switch alone never enables code execution for a workspace.
    #[serde(default)]
    pub code_mode_enabled: bool,
    #[serde(default)]
    pub code_mode_workspace_ids: Vec<String>,
}

const fn default_progressive_threshold() -> u32 {
    20
}

impl Default for McpDiscoveryConfig {
    fn default() -> Self {
        Self {
            mode: McpToolDiscoveryMode::Auto,
            progressive_threshold: default_progressive_threshold(),
            code_mode_enabled: false,
            code_mode_workspace_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpToolPolicy {
    #[serde(default = "default_mcp_tool_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub approval: McpApprovalPolicy,
    /// When `true`, this tool is always eagerly exposed in `tools/list` even in Progressive mode.
    #[serde(default)]
    pub pinned: bool,
}

const fn default_mcp_tool_enabled() -> bool {
    true
}

impl Default for McpToolPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            approval: McpApprovalPolicy::Auto,
            pinned: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ToolRiskClass {
    #[default]
    Read,
    Write,
    Destructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ActionSurface {
    #[default]
    DesktopUi,
    AgentMcp,
    Cron,
}

/// Surface-aware invocation guard separating visibility (Profile) from execution policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpSurfacePolicy {
    pub desktop_ui_allow_destructive: bool,
    pub agent_mcp_allow_destructive: bool,
    pub cron_allow_write: bool,
    pub cron_allow_destructive: bool,
}

impl Default for McpSurfacePolicy {
    fn default() -> Self {
        Self {
            desktop_ui_allow_destructive: true,
            agent_mcp_allow_destructive: false,
            cron_allow_write: false,
            cron_allow_destructive: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpToolInfo {
    pub name: String,
    pub namespaced_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_empty_schema_json")]
    pub input_schema_json: String,
    #[serde(default = "default_mcp_tool_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub approval: McpApprovalPolicy,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub risk_class: ToolRiskClass,
    #[serde(default)]
    pub quarantined: bool,
    #[serde(default)]
    pub quarantine_reason: Option<String>,
    #[serde(default)]
    pub schema_hash: String,
}

fn default_empty_schema_json() -> String {
    "{}".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpResourceInfo {
    pub uri: String,
    pub namespaced_uri: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpPromptInfo {
    pub name: String,
    pub namespaced_name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// Safe public view of a managed MCP server (all secret env/header/OAuth values stay in vault).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpServerView {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub transport: McpTransportKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub secret_env_keys: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub secret_header_keys: Vec<String>,
    #[serde(default)]
    pub oauth: McpOAuthConfig,
    #[serde(default)]
    pub oauth_status: McpOAuthStatus,
    #[serde(default)]
    pub instance_policy: McpInstancePolicy,
    #[serde(default)]
    pub direct_mode: bool,
    #[serde(default)]
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_mcp_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub source_kind: McpSourceKind,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    pub content_hash: String,
    #[serde(default)]
    pub stdio_confirmed: bool,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub latest_known_version: Option<String>,
    #[serde(default)]
    pub default_tool_approval: McpApprovalPolicy,
    #[serde(default)]
    pub sampling_policy: McpApprovalPolicy,
    #[serde(default)]
    pub health: McpHealthStatus,
    #[serde(default)]
    pub health_error: Option<String>,
    #[serde(default)]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub server_version: Option<String>,
    #[serde(default)]
    pub tools: Vec<McpToolInfo>,
    #[serde(default)]
    pub resources: Vec<McpResourceInfo>,
    #[serde(default)]
    pub prompts: Vec<McpPromptInfo>,
    #[serde(default)]
    pub running_instances: usize,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_mcp_timeout_ms() -> u64 {
    30_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpAuditLogEntry {
    pub id: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub server_id: String,
    pub server_name: String,
    pub tool_name: String,
    pub namespaced_name: String,
    pub workspace_id: Option<String>,
    pub thread_id: Option<String>,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub approval_policy: McpApprovalPolicy,
    pub approval_outcome: String,
    pub attention_item_id: Option<String>,
    pub arguments_json: String,
    pub is_error: bool,
    pub error_message: Option<String>,
    pub duration_ms: u64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpReferenceWarning {
    pub workflow_id: String,
    pub workflow_name: String,
    pub matched_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpParsedDraft {
    pub name: String,
    pub transport: McpTransportKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub secret_env_keys: Vec<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub secret_header_keys: Vec<String>,
    #[serde(default)]
    pub suggested_instance_policy: McpInstancePolicy,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub requires_stdio_confirmation: bool,
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpDetectedNativeEntry {
    pub name: String,
    pub harness_id: String,
    pub source_path: String,
    pub is_project_level: bool,
    pub sync_state: CapabilitySyncState,
    pub legato_server_id: Option<String>,
    pub draft: McpParsedDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpOAuthSessionView {
    pub server_id: String,
    pub session_id: String,
    pub status: McpOAuthStatus,
    pub authorize_url: Option<String>,
    pub callback_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct McpBridgeNotificationEvent {
    pub run_token: String,
    pub notification: serde_json::Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SkillSourceKind {
    #[default]
    CreatedInLegato,
    LocalDir,
    LocalFile,
    Zip,
    Git,
    NativeImport,
    ProjectSkill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    Mcp,
    Skill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityConflictAction {
    #[default]
    UpdateLegato,
    KeepCurrent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillScriptInfo {
    pub relative_path: String,
    pub absolute_path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillFileEntry {
    pub relative_path: String,
    pub absolute_path: String,
    pub size_bytes: u64,
    pub is_script: bool,
    pub is_binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillValidationIssue {
    pub severity: String,
    #[serde(default)]
    pub field: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillRevisionView {
    pub revision_id: String,
    pub created_at: i64,
    pub note: String,
    pub content_hash: String,
    #[serde(default)]
    pub source_commit: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillReferenceWarning {
    pub workflow_id: String,
    pub workflow_name: String,
    pub matched_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillView {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub root_path: String,
    pub skill_md_path: String,
    #[serde(default)]
    pub source_kind: SkillSourceKind,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub git_url: Option<String>,
    #[serde(default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub git_subdir: Option<String>,
    #[serde(default)]
    pub git_commit: Option<String>,
    pub content_hash: String,
    #[serde(default)]
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Vec<String>,
    #[serde(default = "default_skill_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub scripts: Vec<SkillScriptInfo>,
    #[serde(default)]
    pub files_count: usize,
    #[serde(default)]
    pub revision_count: usize,
    #[serde(default)]
    pub sync_state: CapabilitySyncState,
    #[serde(default)]
    pub source_diverged: bool,
    #[serde(default)]
    pub symlink_health: Option<String>,
    #[serde(default)]
    pub validation_warnings: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_skill_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillDetectedNativeEntry {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub harness_id: String,
    pub source_path: String,
    pub is_project_level: bool,
    pub sync_state: CapabilitySyncState,
    pub legato_skill_id: Option<String>,
    pub content_hash: String,
    #[serde(default)]
    pub scripts: Vec<SkillScriptInfo>,
    #[serde(default)]
    pub validation_issues: Vec<SkillValidationIssue>,
}

/// User-registered custom ACP-compatible CLI Harness specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CustomAcpHarnessSpec {
    pub id: String,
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
    #[serde(default = "default_skill_enabled")]
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}
