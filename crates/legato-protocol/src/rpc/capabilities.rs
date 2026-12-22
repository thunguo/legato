use std::collections::BTreeMap;

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
    CapabilityConflictAction, CapabilityKind, McpApprovalPolicy, McpAuditLogEntry,
    McpCapabilityScope, McpDetectedNativeEntry, McpDiscoveryConfig, McpInstancePolicy,
    McpOAuthConfig, McpParsedDraft, McpPromptInfo, McpReferenceWarning, McpResourceInfo,
    McpServerView, McpSourceKind, McpSurfacePolicy, McpToolInfo, McpTransportKind,
    SkillDetectedNativeEntry, SkillFileEntry, SkillReferenceWarning, SkillRevisionView,
    SkillScriptInfo, SkillSourceKind, SkillValidationIssue, SkillView,
};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct McpListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpListResult {
    pub servers: Vec<McpServerView>,
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub transport: McpTransportKind,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Secret environment variables stored encrypted in vault (never saved to `mcp.json`).
    #[serde(default)]
    pub secret_env: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Secret HTTP headers stored encrypted in vault (never saved to `mcp.json`).
    #[serde(default)]
    pub secret_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub oauth: Option<McpOAuthConfig>,
    #[serde(default)]
    pub oauth_client_secret: Option<String>,
    #[serde(default)]
    pub instance_policy: Option<McpInstancePolicy>,
    #[serde(default)]
    pub direct_mode: Option<bool>,
    #[serde(default)]
    pub scope: Option<McpCapabilityScope>,
    #[serde(default)]
    pub workspace_ids: Option<Vec<String>>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub source_kind: Option<McpSourceKind>,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub stdio_confirmed: Option<bool>,
    #[serde(default)]
    pub pinned_version: Option<String>,
    #[serde(default)]
    pub default_tool_approval: Option<McpApprovalPolicy>,
    #[serde(default)]
    pub sampling_policy: Option<McpApprovalPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpConfirmStdioParams {
    pub server_id: String,
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpParseJsonParams {
    pub json_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpParseJsonResult {
    pub drafts: Vec<McpParsedDraft>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpImportJsonParams {
    pub json_text: String,
    #[serde(default)]
    pub scope: Option<McpCapabilityScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub confirm_stdio: bool,
    #[serde(default)]
    pub source_kind: Option<McpSourceKind>,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub source_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpImportJsonResult {
    pub servers: Vec<McpServerView>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpDeleteParams {
    pub server_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpDeleteResult {
    pub deleted: bool,
    pub warnings: Vec<McpReferenceWarning>,
    pub stopped_instances: usize,
    pub cleared_secrets: usize,
    pub revoked_oauth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpTestParams {
    pub server_id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub protocol_version: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<McpToolInfo>,
    pub resources: Vec<McpResourceInfo>,
    pub prompts: Vec<McpPromptInfo>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpToolsParams {
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpToolsResult {
    pub tools: Vec<McpToolInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpSetToolPolicyParams {
    pub server_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub approval: Option<McpApprovalPolicy>,
    #[serde(default)]
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpDiscoveryConfigSetParams {
    pub config: McpDiscoveryConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpSetScopeParams {
    pub server_id: String,
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub direct_mode: Option<bool>,
    #[serde(default)]
    pub instance_policy: Option<McpInstancePolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpSetStrictModeParams {
    pub harness_id: String,
    pub strict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpStrictModeResult {
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpOAuthStartParams {
    pub server_id: String,
    #[serde(default)]
    pub open_browser: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpOAuthRevokeParams {
    pub server_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct McpAuditListParams {
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpAuditListResult {
    pub entries: Vec<McpAuditLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct McpScanNativeParams {
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpScanNativeResult {
    pub entries: Vec<McpDetectedNativeEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct McpBridgeRpcParams {
    #[serde(default)]
    pub run_token: Option<String>,
    pub request: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct McpBridgeRpcResult {
    #[serde(default)]
    pub response: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct SkillListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillListResult {
    pub skills: Vec<SkillView>,
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillPreviewParams {
    pub source_kind: SkillSourceKind,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub zip_path: Option<String>,
    #[serde(default)]
    pub git_url: Option<String>,
    #[serde(default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub git_subdir: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub content_md: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillPreviewResult {
    pub valid: bool,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub content_hash: String,
    pub scripts: Vec<SkillScriptInfo>,
    pub files: Vec<SkillFileEntry>,
    pub issues: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillInstallParams {
    pub source_kind: SkillSourceKind,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub zip_path: Option<String>,
    #[serde(default)]
    pub git_url: Option<String>,
    #[serde(default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub git_subdir: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub content_md: Option<String>,
    #[serde(default)]
    pub scope: Option<McpCapabilityScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub source_harness: Option<String>,
    #[serde(default)]
    pub overwrite_skill_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillInstallResult {
    pub skill: SkillView,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillReadParams {
    pub skill_id: String,
    #[serde(default)]
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillReadResult {
    pub skill: SkillView,
    pub skill_md: String,
    pub files: Vec<SkillFileEntry>,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub file_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillSaveParams {
    pub skill_id: String,
    pub content_md: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillSaveResult {
    pub skill: SkillView,
    pub revision: SkillRevisionView,
    pub validation_issues: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillHistoryParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillHistoryResult {
    pub skill_id: String,
    pub revisions: Vec<SkillRevisionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillRollbackParams {
    pub skill_id: String,
    pub revision_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillUpdateParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillUpdateResult {
    pub skill: SkillView,
    pub updated: bool,
    pub previous_hash: String,
    pub new_hash: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillSetScopeParams {
    pub skill_id: String,
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillDeleteParams {
    pub skill_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SkillDeleteResult {
    pub deleted: bool,
    pub warnings: Vec<SkillReferenceWarning>,
    pub removed_revisions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct CapabilityScanParams {
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilityScanResult {
    pub mcp_entries: Vec<McpDetectedNativeEntry>,
    pub skill_entries: Vec<SkillDetectedNativeEntry>,
    pub unimported_mcp_count: usize,
    pub unimported_skill_count: usize,
    pub diverged_mcp_count: usize,
    pub diverged_skill_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilityMcpImportItem {
    pub name: String,
    pub harness_id: String,
    pub source_path: String,
    #[serde(default)]
    pub is_project_level: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilitySkillImportItem {
    pub source_path: String,
    pub harness_id: String,
    #[serde(default)]
    pub is_project_level: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct CapabilityImportParams {
    #[serde(default)]
    pub mcp_items: Vec<CapabilityMcpImportItem>,
    #[serde(default)]
    pub skill_items: Vec<CapabilitySkillImportItem>,
    #[serde(default)]
    pub scope: Option<McpCapabilityScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub confirm_stdio: bool,
    #[serde(default)]
    pub conflict_action: CapabilityConflictAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilityImportResult {
    pub imported_mcps: Vec<McpServerView>,
    pub imported_skills: Vec<SkillView>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilityScopeSetParams {
    pub kind: CapabilityKind,
    pub id: String,
    pub scope: McpCapabilityScope,
    #[serde(default)]
    pub workspace_ids: Vec<String>,
    #[serde(default)]
    pub harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CapabilityScopeSetResult {
    pub kind: CapabilityKind,
    #[serde(default)]
    pub mcp: Option<McpServerView>,
    #[serde(default)]
    pub skill: Option<SkillView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpApproveQuarantineParams {
    pub server_id: String,
    pub tool_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct McpSurfacePolicySetParams {
    pub policy: McpSurfacePolicy,
}
