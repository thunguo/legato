use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{
    AgentAuthEvent, AgentBinding, AgentInfo, AgentSelection, AttentionDecisionAction,
    AttentionItem, AttentionLane, AttentionMessage, AttentionStatus, AutoRoutingConfig,
    CapabilityConflictAction, CapabilityKind, DaemonStatus, DiffFile, EntityReference,
    ExecutionSlot, ExternalEditor, FailoverOfferEvent, FilePatchPick, ForgeKind, FuseStrategy,
    GatewayStatus, GatewayWireProtocol, HandoffReceipt, IsolationMode, LocalEngineInfo,
    McpApprovalPolicy, McpAuditLogEntry, McpBridgeNotificationEvent, McpCapabilityScope,
    McpDetectedNativeEntry, McpInstancePolicy, McpOAuthConfig, McpOAuthSessionView, McpParsedDraft,
    McpPromptInfo, McpReferenceWarning, McpResourceInfo, McpServerView, McpSourceKind, McpToolInfo,
    McpTransportKind, MemoryImportCandidate, MemoryItem, MemoryKind, MemoryRevision, MemoryScope,
    MemorySource, MemoryState, MemoryStorage, MemoryUpdatedEvent, Message, MessageSearchHit,
    NodeStatus, Patch, PermissionMode, Project, ProviderConfigView, ProviderHealthInfo,
    ProviderPresetInfo, ReviewComment, RoutingGroupInfo, RoutingMemberInfo, RoutingStrategy,
    RuleCategory, RuleMemory, RuleScope, Run, RunNode, RunShape, RunStatus, SetupAction,
    SetupEvent, SetupPtyOutputEvent, SkillDetectedNativeEntry, SkillFileEntry,
    SkillReferenceWarning, SkillRevisionView, SkillScriptInfo, SkillSourceKind,
    SkillValidationIssue, SkillView, SlotCooldownInfo, SnapshotSummary, TerminalBlock,
    TerminalOutputEvent, Thread, WorkflowRecord, WorkflowTemplate, Workspace, WorkspaceMode,
};
use crate::error::RpcError;
use crate::workflow::{WorkflowDef, WorkflowValidation};

/// Protocol major version negotiated in `daemon.hello`.
pub const PROTOCOL_VERSION: u32 = 2;

/// JSON-RPC 2.0 request envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    #[must_use]
    pub fn new(id: impl Into<String>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// JSON-RPC 2.0 response envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    #[must_use]
    pub fn ok(id: impl Into<String>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: impl Into<String>, error: RpcError) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            result: None,
            error: Some(error),
        }
    }
}

/// Unidirectional server -> client real-time push event (zero polling).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PushEvent {
    DaemonStatus(DaemonStatus),
    ThreadUpdated(Thread),
    MessageCreated(Message),
    RunUpdated(Run),
    RunNodeUpdated(RunNode),
    RunDelta(RunDeltaEvent),
    HandoffPrepared(HandoffReceipt),
    PatchUpdated(Patch),
    AttentionChanged(AttentionItem),
    AttentionMessageAdded(AttentionMessage),
    AgentStatusChanged(AgentInfo),
    AgentSetupProgress(SetupEvent),
    AgentAuthUpdated(AgentAuthEvent),
    SetupPtyOutput(SetupPtyOutputEvent),
    GatewayUpdated(GatewayStatus),
    FailoverOffered(FailoverOfferEvent),
    TerminalOutput(TerminalOutputEvent),
    TerminalBlockUpdated(TerminalBlock),
    McpStateChanged(McpServerView),
    McpOAuthUpdated(McpOAuthSessionView),
    McpBridgeNotification(McpBridgeNotificationEvent),
    SkillStateChanged(SkillView),
    MemorySuggested(MemoryItem),
    MemoryUpdated(MemoryUpdatedEvent),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDeltaEvent {
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    pub agent_id: Option<String>,
    pub chunk: String,
    pub done: bool,
}

/// Multiplexed frame carried over UDS (NDJSON) or WebSocket (JSON text).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum WireFrame {
    Response { response: RpcResponse },
    Push { seq: u64, push: Box<PushEvent> },
}

// ---------------------------------------------------------------------------
// Typed RPC Parameters & Results
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonHelloParams {
    pub client_name: String,
    pub client_version: String,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonHelloResult {
    pub compatible: bool,
    pub daemon_version: String,
    pub protocol_version: u32,
    pub status: DaemonStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ShutdownForUpgradeParams {
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub grace_period_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShutdownForUpgradeResult {
    pub accepted: bool,
    pub drained_runs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceCreateParams {
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub mode: WorkspaceMode,
    #[serde(default)]
    pub default_isolation: IsolationMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceListResult {
    pub workspaces: Vec<Workspace>,
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCreateParams {
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub git_remote: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadCreateParams {
    pub workspace_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub mode: WorkspaceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ThreadListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadListResult {
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadGetParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadSnapshot {
    pub thread: Thread,
    pub messages: Vec<Message>,
    pub runs: Vec<Run>,
    pub nodes: Vec<RunNode>,
    pub patches: Vec<Patch>,
    pub attention_items: Vec<AttentionItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSearchParams {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSearchResult {
    pub hits: Vec<MessageSearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStartParams {
    pub thread_id: String,
    pub prompt: String,
    pub shape: RunShape,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
    #[serde(default)]
    pub isolation_mode: IsolationMode,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default)]
    pub workflow_yaml: Option<String>,
    #[serde(default)]
    pub workflow_def_id: Option<String>,
    #[serde(default)]
    pub references: Vec<EntityReference>,
    #[serde(default)]
    pub excluded_memory_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunStartResult {
    pub run: Run,
    pub nodes: Vec<RunNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCancelParams {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCancelResult {
    pub run_id: String,
    pub status: RunStatus,
}

// ---------------------------------------------------------------------------
// Application-Level Attention Bus & Reliable Replay RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AttentionListParams {
    #[serde(default)]
    pub lane: Option<AttentionLane>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub status: Option<AttentionStatus>,
    #[serde(default)]
    pub include_resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionListResult {
    pub items: Vec<AttentionItem>,
    pub actionable_count: usize,
    pub unread_activity_count: usize,
    pub latest_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionGetParams {
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionResolveParams {
    pub item_id: String,
    pub expected_version: i64,
    pub client_request_id: String,
    pub action: AttentionDecisionAction,
    #[serde(default)]
    pub selected_option_ids: Vec<String>,
    #[serde(default)]
    pub answer_text: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub chosen_node_id: Option<String>,
    #[serde(default)]
    pub decided_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionResolveResult {
    pub item: AttentionItem,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub idempotent_replay: bool,
    #[serde(default)]
    pub auto_resolved_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAskParams {
    pub item_id: String,
    pub expected_version: i64,
    pub client_request_id: String,
    pub question: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionAskResult {
    pub item: AttentionItem,
    pub message: Option<AttentionMessage>,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionMarkReadParams {
    pub item_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionMarkReadResult {
    pub updated_count: usize,
    pub unread_activity_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionRetrySummaryParams {
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct EventsReplayParams {
    pub since_seq: u64,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SequencedPushEvent {
    pub seq: u64,
    pub event: PushEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventsReplayResult {
    pub events: Vec<SequencedPushEvent>,
    pub latest_seq: u64,
    pub oldest_seq: u64,
    pub needs_snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RuleListParams {
    #[serde(default)]
    pub scope: Option<RuleScope>,
    #[serde(default)]
    pub scope_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleListResult {
    pub rules: Vec<RuleMemory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: RuleScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    pub category: RuleCategory,
    pub title: String,
    pub content_md: String,
    #[serde(default)]
    pub pinned: bool,
}

// ---------------------------------------------------------------------------
// Redesigned Rules & Memory RPCs (`memory.*`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MemoryListParams {
    #[serde(default)]
    pub scope: Option<MemoryScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub state: Option<MemoryState>,
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryListResult {
    pub items: Vec<MemoryItem>,
    pub global_rev: i64,
    pub rules_tokens_est: usize,
    pub rules_over_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    pub content_md: String,
    #[serde(default)]
    pub source: Option<MemorySource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryDeleteResult {
    pub deleted: bool,
    pub item: Option<MemoryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUndoParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUndoResult {
    pub item: MemoryItem,
    pub restored_from_archive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRevisionsParams {
    pub memory_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRevisionsResult {
    pub revisions: Vec<MemoryRevision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryResolveSuggestionParams {
    pub id: String,
    pub accept: bool,
    #[serde(default)]
    pub scope: Option<MemoryScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    #[serde(default)]
    pub content_md: Option<String>,
    #[serde(default)]
    pub replace_memory_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MemoryPreviewInjectionParams {
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub excluded_memory_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPreviewInjectionResult {
    pub rules: Vec<MemoryItem>,
    pub memories: Vec<MemoryItem>,
    pub repo_docs: Vec<String>,
    pub rules_tokens_est: usize,
    pub memories_tokens_est: usize,
    pub rules_over_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MemoryImportScanParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryImportScanResult {
    pub candidates: Vec<MemoryImportCandidate>,
    pub unimported_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryImportApplyItem {
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    pub content_md: String,
    pub source_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryImportApplyParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub items: Vec<MemoryImportApplyItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryImportApplyResult {
    pub imported: Vec<MemoryItem>,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryExportToCliParams {
    pub agent_id: String,
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryExportToCliResult {
    pub target_path: String,
    pub backup_path: Option<String>,
    pub exported_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowValidateParams {
    pub yaml_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowValidateResult {
    pub parsed: Option<WorkflowDef>,
    pub validation: WorkflowValidation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowSaveParams {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub yaml_source: String,
    #[serde(default)]
    pub schedule_cron: Option<String>,
    #[serde(default)]
    pub schedule_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowListResult {
    pub workflows: Vec<WorkflowRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorkflowTemplatesParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowTemplatesResult {
    pub templates: Vec<WorkflowTemplate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRenderYamlParams {
    pub workflow: WorkflowDef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRenderYamlResult {
    pub yaml_source: String,
    pub validation: WorkflowValidation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowSaveRepoParams {
    pub workspace_id: String,
    pub slug: String,
    pub yaml_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowSaveRepoResult {
    pub rel_path: String,
    pub workflow: WorkflowDef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalRunParams {
    pub workspace_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalListParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalListResult {
    pub blocks: Vec<TerminalBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalTroubleshootParams {
    pub block_id: String,
    pub thread_id: String,
    pub agent: AgentSelection,
    #[serde(default)]
    pub extra_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStageParams {
    pub workspace_id: String,
    pub paths: Vec<String>,
    pub stage: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitGenerateCommitParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitGenerateCommitResult {
    pub message: String,
    pub staged_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitParams {
    pub workspace_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitCommitResult {
    pub commit_sha: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitPushParams {
    pub workspace_id: String,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitPushResult {
    pub pushed: bool,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFetchForgeParams {
    pub workspace_id: String,
    pub kind: ForgeKind,
    pub number: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentListResult {
    pub agents: Vec<AgentInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchGetDiffParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchGetDiffResult {
    pub patch: Patch,
    pub diff_text: String,
    pub files: Vec<DiffFile>,
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchApplyHunksParams {
    pub patch_id: String,
    pub hunk_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCrossDiscussParams {
    pub source_run_id: String,
    #[serde(default)]
    pub focus_prompt: Option<String>,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInviteAgentParams {
    pub source_run_id: String,
    pub agent: AgentSelection,
    #[serde(default)]
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFuseParams {
    pub source_run_id: String,
    pub strategy: FuseStrategy,
    #[serde(default)]
    pub adopt_patch_id: Option<String>,
    #[serde(default)]
    pub file_picks: Vec<FilePatchPick>,
    #[serde(default)]
    pub synthesizer: Option<AgentSelection>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub apply_immediately: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunFuseResult {
    pub strategy: FuseStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStartResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulePromoteFromRunParams {
    pub run_id: String,
    pub title: String,
    pub scope: RuleScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceReadFileParams {
    pub workspace_id: String,
    pub rel_path: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceReadFileResult {
    pub rel_path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceWriteFileParams {
    pub workspace_id: String,
    pub rel_path: String,
    pub content: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceWriteFileResult {
    pub rel_path: String,
    pub bytes_written: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceOpenExternalParams {
    pub workspace_id: String,
    pub editor: ExternalEditor,
    #[serde(default)]
    pub rel_path: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceOpenExternalResult {
    pub launched: bool,
    pub target_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchVerifyParams {
    pub patch_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchApplyParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchRevertParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchCommentParams {
    pub patch_id: String,
    pub file_path: String,
    pub line_number: u32,
    pub body: String,
    #[serde(default)]
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchDispatchFixParams {
    pub patch_id: String,
    #[serde(default)]
    pub comment_id: Option<String>,
    pub instruction: String,
    pub agent: AgentSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSetupParams {
    pub agent_id: String,
    pub action: SetupAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSetupResult {
    pub started: bool,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceListFilesParams {
    pub workspace_id: String,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceListFilesResult {
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotListParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotListResult {
    pub snapshots: Vec<SnapshotSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRestoreParams {
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRestoreResult {
    pub snapshot_id: String,
    pub restored_files: usize,
    pub removed_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDeleteParams {
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDeleteResult {
    pub deleted: bool,
}

/// Summary of a node status change (used in tests and lightweight clients).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeStatusSummary {
    pub node_id: String,
    pub status: NodeStatus,
}

// ---------------------------------------------------------------------------
// Independent Local Gateway, Provider Vault, Native Auth & Mini-PTY RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPresetsResult {
    pub presets: Vec<ProviderPresetInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderListResult {
    pub providers: Vec<ProviderConfigView>,
    pub health: Vec<ProviderHealthInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub models: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderResetHealthParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingListResult {
    pub groups: Vec<RoutingGroupInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMemberInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBindingEntry {
    pub agent_id: String,
    pub binding: AgentBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBindingsResult {
    pub bindings: Vec<AgentBindingEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentBindingSetParams {
    pub agent_id: String,
    pub binding: AgentBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCliSyncParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCliSyncResult {
    pub synced: bool,
    pub backup_path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAuthStartParams {
    pub agent_id: String,
    pub method_id: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAuthStartResult {
    pub started: bool,
    pub event: AgentAuthEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAuthCancelParams {
    pub agent_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAuthCancelResult {
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyStartParams {
    pub agent_id: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyStartResult {
    pub session_id: String,
    pub agent_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyWriteParams {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyResizeParams {
    pub session_id: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyCloseParams {
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyAckResult {
    pub ok: bool,
}

// ---------------------------------------------------------------------------
// Unified Auto-Routing, Cross-Subscription Failover & Local Engine RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRoutingGetResult {
    pub config: AutoRoutingConfig,
    pub cooldowns: Vec<SlotCooldownInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRoutingSetParams {
    pub config: AutoRoutingConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRoutingPreviewParams {
    pub prompt: String,
    #[serde(default)]
    pub isolation_mode: Option<IsolationMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRoutingResetCooldownParams {
    #[serde(default)]
    pub slot_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalEnginesResult {
    pub engines: Vec<LocalEngineInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunHandoffContinueParams {
    pub run_id: String,
    pub target_slot: ExecutionSlot,
}

// ---------------------------------------------------------------------------
// MCP Capability Hub RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpListResult {
    pub servers: Vec<McpServerView>,
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpConfirmStdioParams {
    pub server_id: String,
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpParseJsonParams {
    pub json_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpParseJsonResult {
    pub drafts: Vec<McpParsedDraft>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpImportJsonResult {
    pub servers: Vec<McpServerView>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpDeleteParams {
    pub server_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpDeleteResult {
    pub deleted: bool,
    pub warnings: Vec<McpReferenceWarning>,
    pub stopped_instances: usize,
    pub cleared_secrets: usize,
    pub revoked_oauth: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpTestParams {
    pub server_id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolsParams {
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolsResult {
    pub tools: Vec<McpToolInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSetToolPolicyParams {
    pub server_id: String,
    pub tool_name: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub approval: Option<McpApprovalPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSetStrictModeParams {
    pub harness_id: String,
    pub strict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpStrictModeResult {
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthStartParams {
    pub server_id: String,
    #[serde(default)]
    pub open_browser: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthRevokeParams {
    pub server_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAuditListResult {
    pub entries: Vec<McpAuditLogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct McpScanNativeParams {
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpScanNativeResult {
    pub entries: Vec<McpDetectedNativeEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpBridgeRpcParams {
    #[serde(default)]
    pub run_token: Option<String>,
    pub request: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpBridgeRpcResult {
    #[serde(default)]
    pub response: Option<Value>,
}

// ---------------------------------------------------------------------------
// Skill Lifecycle & Unified Capability Scan / Import RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillListResult {
    pub skills: Vec<SkillView>,
    pub strict_harnesses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInstallResult {
    pub skill: SkillView,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReadParams {
    pub skill_id: String,
    #[serde(default)]
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReadResult {
    pub skill: SkillView,
    pub skill_md: String,
    pub files: Vec<SkillFileEntry>,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub file_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSaveParams {
    pub skill_id: String,
    pub content_md: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSaveResult {
    pub skill: SkillView,
    pub revision: SkillRevisionView,
    pub validation_issues: Vec<SkillValidationIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillHistoryParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillHistoryResult {
    pub skill_id: String,
    pub revisions: Vec<SkillRevisionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRollbackParams {
    pub skill_id: String,
    pub revision_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUpdateParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUpdateResult {
    pub skill: SkillView,
    pub updated: bool,
    pub previous_hash: String,
    pub new_hash: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDeleteParams {
    pub skill_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDeleteResult {
    pub deleted: bool,
    pub warnings: Vec<SkillReferenceWarning>,
    pub removed_revisions: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CapabilityScanParams {
    #[serde(default)]
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityScanResult {
    pub mcp_entries: Vec<McpDetectedNativeEntry>,
    pub skill_entries: Vec<SkillDetectedNativeEntry>,
    pub unimported_mcp_count: usize,
    pub unimported_skill_count: usize,
    pub diverged_mcp_count: usize,
    pub diverged_skill_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityMcpImportItem {
    pub name: String,
    pub harness_id: String,
    pub source_path: String,
    #[serde(default)]
    pub is_project_level: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySkillImportItem {
    pub source_path: String,
    pub harness_id: String,
    #[serde(default)]
    pub is_project_level: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityImportResult {
    pub imported_mcps: Vec<McpServerView>,
    pub imported_skills: Vec<SkillView>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityScopeSetResult {
    pub kind: CapabilityKind,
    #[serde(default)]
    pub mcp: Option<McpServerView>,
    #[serde(default)]
    pub skill: Option<SkillView>,
}
