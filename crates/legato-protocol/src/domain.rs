use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Progressive UI & workspace mode: Calm Studio vs Engineering ADE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    Calm,
    Engineering,
}

/// Isolation policy when running an agent against a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IsolationMode {
    #[default]
    DirectSnapshot,
    WorktreeCow,
    ReadOnly,
}

/// Permission confirmation policy for interactive tool calls during a Run.
///
/// - `Ask` (default for writable runs): mutating tools & commands route to the global Attention Bus
///   so the user approves or denies from the Inbox without switching sessions.
/// - `Auto`: allow workspace edits/commands automatically without prompting.
/// - `ReadOnly`: disallow mutating tools (enforced automatically when `IsolationMode::ReadOnly`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Ask,
    Auto,
    ReadOnly,
}

/// Polymorphic execution shape of a `Run`.
///
/// One unified Run model covers Single Agent, Cross-Discussion, Multi-Model
/// Comparison, and Declarative DAG workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunShape {
    #[default]
    Single,
    Discuss,
    Compare,
    Dag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    #[default]
    Queued,
    Running,
    WaitingApproval,
    Succeeded,
    Failed,
    Cancelled,
}

/// The three and only three node kinds in Legato v2's declarative DAG model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Agent,
    Command,
    Gate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    #[default]
    Pending,
    Running,
    WaitingApproval,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    #[default]
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PatchApplyStatus {
    #[default]
    Draft,
    Applied,
    Reverted,
    Conflict,
}

/// All Attention Bus inbox item kinds (blocking actionable items + non-blocking activity feed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionKind {
    // --- Actionable (blocking, counts in Inbox badge) ---
    Permission,
    Question,
    HumanGate,
    CandidatePick,
    FailoverOffer,
    /// Reserved for MCP Hub (tool approval when policy = "ask").
    McpToolApproval,
    /// Reserved for MCP Hub (server-initiated elicitation prompt).
    McpElicitation,
    /// Reserved for MCP Hub (server-initiated sampling confirmation).
    McpSampling,
    // --- Activity feed (non-blocking, separate unread counter) ---
    RunCompleted,
    RunFailed,
    HandoffDone,
}

impl AttentionKind {
    #[must_use]
    pub const fn is_blocking(self) -> bool {
        !matches!(self, Self::RunCompleted | Self::RunFailed | Self::HandoffDone)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionLane {
    Actionable,
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttentionStatus {
    #[default]
    Pending,
    Asking,
    AwaitingDelivery,
    NeedsRedo,
    Resolved,
    Expired,
    Unread,
    Read,
}

impl AttentionStatus {
    #[must_use]
    pub const fn counts_in_badge(self, blocking: bool) -> bool {
        blocking && matches!(self, Self::Pending | Self::NeedsRedo)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttentionDeliveryState {
    #[default]
    None,
    Queued,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSummaryState {
    #[default]
    None,
    Summarizing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSummaryOutcome {
    Succeeded,
    Partial,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionAskMode {
    Bypass,
    Queued,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttentionAskStatus {
    #[default]
    Queued,
    Running,
    Answered,
    Failed,
}

/// Explicit typed decision action — approvals can ONLY be triggered by an explicit action,
/// NEVER inferred from free-form text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionDecisionAction {
    Allow,
    AllowSimilar,
    Deny,
    Answer,
    ChooseCandidate,
    AcceptFailover,
    DeclineFailover,
}

/// How an optional supplementary note attached to a decision was delivered to the harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoteDeliveryMode {
    #[default]
    None,
    InlineWithResponse,
    QueuedAsNextMessage,
}

/// Legacy RuleScope kept temporarily for wire compatibility with `rule.*` RPCs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleScope {
    Global,
    Project,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleCategory {
    Instruction,
    Preference,
    Decision,
    Fact,
}

/// Redesign §3 & §4.1: strictly two user-facing scopes — Personal (follows you) and Workspace (follows this repo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Personal,
    Workspace,
}

/// Redesign §3 & §4.1: strictly two kinds — Rule (always injected) and Memory (recalled on demand).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Rule,
    Memory,
}

/// Redesign D1: Workspace rules can live locally in ~/.legato-v2 or in the repo's managed AGENTS.md block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStorage {
    #[default]
    Local,
    SharedAgentsMd,
}

/// Redesign §4.1: Suggested items come from agent proposals (`legato_remember`) and NEVER take effect until accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryState {
    #[default]
    Active,
    Suggested,
    Archived,
}

/// Provenance of a `MemoryItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemorySource {
    Manual,
    AgentSuggested {
        agent_id: String,
        run_id: String,
        thread_id: String,
    },
    Imported {
        path: String,
    },
    Correction {
        thread_id: String,
    },
}

/// Redesigned unified Rules & Memory entity (§4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub scope: MemoryScope,
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    pub storage: MemoryStorage,
    pub state: MemoryState,
    pub content_md: String,
    pub source: MemorySource,
    pub last_used_at: Option<i64>,
    pub use_count: u32,
    pub rev: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Revision snapshot for real Undo & version history (§4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRevision {
    pub seq: i64,
    pub memory_id: String,
    pub rev: u32,
    pub content_md: String,
    pub state: MemoryState,
    pub changed_by: String,
    pub created_at: i64,
}

/// Candidate discovered during first-run read-only scan of AGENTS.md / CLAUDE.md / .cursor/rules / CLI files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryImportCandidate {
    pub id: String,
    pub scope: MemoryScope,
    pub kind: MemoryKind,
    pub content_md: String,
    pub source_path: String,
    pub source_label: String,
    pub already_imported: bool,
}

/// Push payload when rules/memories change or sync externally from AGENTS.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryUpdatedEvent {
    pub workspace_id: Option<String>,
    pub memory_id: Option<String>,
    pub global_rev: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentAvailability {
    Ready,
    MissingCli,
    NeedsAuth,
    #[default]
    Unknown,
    Mock,
}

/// Core Concept 1: Workspace / Project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub mode: WorkspaceMode,
    pub default_isolation: IsolationMode,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    pub git_remote: Option<String>,
    pub default_branch: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Core Concept 2: Thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub title: String,
    pub mode: WorkspaceMode,
    pub pinned: bool,
    pub archived: bool,
    pub active_run_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Core Concept 3: Polymorphic Run (`single | discuss | compare | dag`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub thread_id: String,
    pub shape: RunShape,
    pub status: RunStatus,
    pub isolation_mode: IsolationMode,
    pub prompt: String,
    pub primary_agent_id: Option<String>,
    pub workflow_def_id: Option<String>,
    pub base_snapshot_id: Option<String>,
    pub summary_md: Option<String>,
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunNode {
    pub id: String,
    pub run_id: String,
    pub node_key: String,
    pub kind: NodeKind,
    pub label: String,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    pub status: NodeStatus,
    pub deps: Vec<String>,
    pub worktree_path: Option<String>,
    pub input_text: Option<String>,
    pub output_md: String,
    pub exit_code: Option<i32>,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cost_usd: f64,
    pub error_code: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub role: MessageRole,
    pub agent_id: Option<String>,
    pub content_md: String,
    #[serde(default)]
    pub tag: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageSearchHit {
    pub message_id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub snippet: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchFileSummary {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub status: String,
}

/// Core Concept 4: Patch & Verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    pub id: String,
    pub run_id: String,
    pub node_id: Option<String>,
    pub thread_id: String,
    pub title: String,
    pub summary: String,
    pub base_ref: Option<String>,
    pub target_branch: Option<String>,
    pub worktree_path: Option<String>,
    pub diff_blob_hash: String,
    pub files_changed: Vec<PatchFileSummary>,
    pub verification_status: VerificationStatus,
    pub verification_log: Option<String>,
    pub apply_status: PatchApplyStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: String,
    pub patch_id: String,
    pub file_path: String,
    pub line_number: u32,
    pub author: String,
    pub body: String,
    pub resolved: bool,
    pub created_at: i64,
}

/// Structured selectable option presented by an `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub high_impact: bool,
}

/// Model-generated structured completion summary (NEVER rule-concatenated!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionSummary {
    pub headline: String,
    pub summary: String,
    pub outcome: AttentionSummaryOutcome,
    #[serde(default)]
    pub next_steps: Vec<String>,
    #[serde(default)]
    pub generated_by_agent: Option<String>,
    #[serde(default)]
    pub generated_by_slot: Option<String>,
}

/// Persisted user decision on a blocking `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionDecision {
    pub action: AttentionDecisionAction,
    #[serde(default)]
    pub selected_option_ids: Vec<String>,
    #[serde(default)]
    pub answer_text: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub note_delivery: NoteDeliveryMode,
    #[serde(default)]
    pub chosen_node_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// One follow-up ask Q&A exchange attached to an `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionMessage {
    pub id: String,
    pub item_id: String,
    pub question: String,
    pub responder_agent_id: Option<String>,
    pub responder_slot_key: Option<String>,
    pub mode: AttentionAskMode,
    pub status: AttentionAskStatus,
    pub answer_md: Option<String>,
    pub bypass_run_id: Option<String>,
    pub client_request_id: Option<String>,
    pub created_at: i64,
    pub answered_at: Option<i64>,
}

/// Core Concept 5: Global Application-Level Attention Bus Item (Actionable + Activity).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttentionItem {
    pub id: String,
    pub kind: AttentionKind,
    pub blocking: bool,
    pub status: AttentionStatus,
    pub version: i64,
    pub workspace_id: String,
    pub workspace_name: String,
    pub thread_id: String,
    pub thread_title: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub agent_id: Option<String>,
    pub slot_key: Option<String>,
    pub slot_label: Option<String>,
    pub group_key: Option<String>,
    pub title: String,
    pub question: String,
    pub consequence: String,
    pub evidence_json: String,
    #[serde(default)]
    pub options: Vec<AttentionOption>,
    pub original_input: String,
    pub summary: Option<AttentionSummary>,
    pub summary_state: AttentionSummaryState,
    pub summary_error: Option<String>,
    pub decision: Option<AttentionDecision>,
    pub decided_by: Option<String>,
    pub delivery_state: AttentionDeliveryState,
    pub delivery_error: Option<String>,
    pub resolver_ref: Option<String>,
    pub expire_reason: Option<String>,
    pub read_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub messages: Vec<AttentionMessage>,
}

/// Core Concept 6: Rules & Memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleMemory {
    pub id: String,
    pub scope: RuleScope,
    pub scope_id: Option<String>,
    pub category: RuleCategory,
    pub title: String,
    pub content_md: String,
    pub pinned: bool,
    pub source_run_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Stored declarative workflow definition (with optional cron schedule).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRecord {
    pub id: String,
    pub workspace_id: Option<String>,
    pub name: String,
    pub description: String,
    pub yaml_source: String,
    pub schedule_cron: Option<String>,
    pub schedule_enabled: bool,
    pub next_run_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Explicitly declared adapter capabilities so UI degrades cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AgentCapabilities {
    pub streaming: bool,
    pub native_session_resume: bool,
    pub tool_permissions: bool,
    pub structured_diff: bool,
    pub vision: bool,
    pub cost_reporting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    HotResume,
    CrossAgentPacket,
    Fresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupAction {
    Install,
    Login,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupStage {
    Running,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    File,
    Thread,
    Patch,
    Rule,
}

/// Explicitly selected `@` entity chip attached by the user in the Composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityReference {
    pub kind: ReferenceKind,
    pub id: String,
    pub label: String,
}

/// Live Context Spine receipt emitted when preparing hot resume or cross-agent handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffReceipt {
    pub run_id: String,
    pub thread_id: String,
    pub from_agent_id: Option<String>,
    pub to_agent_id: String,
    pub mode: HandoffMode,
    pub rules_count: usize,
    #[serde(default)]
    pub memory_ids: Vec<String>,
    pub diff_files_count: usize,
    pub summary_preview: String,
    pub created_at: i64,
}

/// Streaming setup progress for Magpie-style in-app CLI install and OAuth login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupEvent {
    pub agent_id: String,
    pub action: SetupAction,
    pub stage: SetupStage,
    pub line: String,
    pub auth_url: Option<String>,
    pub exit_code: Option<i32>,
}

/// Summary of an atomic workspace rollback checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub id: String,
    pub thread_id: String,
    pub run_id: Option<String>,
    pub kind: String,
    pub git_head: Option<String>,
    pub file_count: usize,
    pub created_at: i64,
}

/// One dynamically discovered model offered by a local CLI agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethodKind {
    OauthBrowser,
    DeviceCode,
    ApiKey,
    InteractivePty,
}

/// One structured authentication method advertised by a CLI (ACP `authMethods`, Codex login, Claude auth).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub kind: AuthMethodKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayWireProtocol {
    Anthropic,
    #[serde(rename = "openai_chat")]
    OpenAiChat,
    #[serde(rename = "openai_responses")]
    OpenAiResponses,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderHealthState {
    Healthy,
    CoolingDown,
    CircuitOpen,
    AuthInvalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    #[default]
    PriorityOrder,
    RoundRobin,
    LeastLatency,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderPresetInfo {
    pub id: String,
    pub name: String,
    pub protocol: GatewayWireProtocol,
    pub base_url: String,
    pub default_models: Vec<String>,
    pub docs_hint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderHealthInfo {
    pub provider_id: String,
    pub host: String,
    pub state: ProviderHealthState,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub ewma_ttfb_ms: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingMemberInfo {
    pub provider_id: String,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingGroupInfo {
    pub id: String,
    pub name: String,
    pub strategy: RoutingStrategy,
    pub members: Vec<RoutingMemberInfo>,
}

/// Zero-pollution per-agent execution source inside Legato.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayStatus {
    pub running: bool,
    pub listen_url: String,
    pub port: u16,
    pub provider_count: usize,
    pub enabled_provider_count: usize,
    pub routing_group_count: usize,
    pub health: Vec<ProviderHealthInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPtyOutputEvent {
    pub session_id: String,
    pub agent_id: String,
    pub chunk: String,
    pub exited: bool,
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    pub install_hint: Option<String>,
    pub login_hint: Option<String>,
    pub diagnostics: Option<String>,
}

/// One OSC-133 structured terminal command block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalBlock {
    pub id: String,
    pub workspace_id: String,
    pub command: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub running: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// Real-time streaming terminal chunk pushed from `legatod`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalOutputEvent {
    pub block_id: String,
    pub workspace_id: String,
    pub chunk: String,
    pub done: bool,
}

/// Built-in or repository-stored declarative workflow template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source: String,
    pub rel_path: Option<String>,
    pub yaml_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitFileEntry {
    pub path: String,
    pub staged: bool,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeEntry {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitStatusSummary {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub files: Vec<GitFileEntry>,
    pub worktrees: Vec<GitWorktreeEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    Issue,
    Pr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgeContextItem {
    pub provider: String,
    pub kind: ForgeKind,
    pub number: String,
    pub title: String,
    pub body_md: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEditor {
    Cursor,
    Vscode,
    Zed,
    Finder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuseStrategy {
    AdoptCandidate,
    MixByFile,
    AgentSynthesize,
}

/// One parsed diff hunk within a unified patch for Hunk-level keep/revert review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHunk {
    pub hunk_id: String,
    pub file_path: String,
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub additions: u32,
    pub deletions: u32,
    pub lines: Vec<String>,
}

/// Structured per-file view of a unified diff for PR-grade Patch & Verify UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub hunks: Vec<DiffHunk>,
}

/// File pick mapping for `FuseStrategy::MixByFile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePatchPick {
    pub file_path: String,
    pub patch_id: String,
}

/// Agent + optional model, reasoning effort, discussion role tag, and optional per-run binding override.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSelection {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_override: Option<AgentBinding>,
}

/// Policy controlling automatic vs confirmation-gated cross-subscription failover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailoverPolicyMode {
    #[default]
    SmartTiered,
    AlwaysAuto,
    ManualOnly,
}

/// Structured execution failure classification for CLI harnesses and official subscriptions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

const fn default_slot_enabled() -> bool {
    true
}

/// Prompt/access auto-routing rule mapping matching tasks to a target `ExecutionSlot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Live cooldown snapshot for one execution slot (`agent_id::native_official` or `agent_id::gateway::<target>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotCooldownInfo {
    pub slot_key: String,
    pub state: ProviderHealthState,
    pub failure_kind: Option<ExecutionFailureKind>,
    pub cooldown_remaining_secs: u64,
    pub consecutive_failures: u32,
    pub last_error: Option<String>,
}

/// Live localhost probe result for Ollama / LM Studio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRouteDecision {
    pub slot: ExecutionSlot,
    pub reason: String,
    pub matched_rule_name: Option<String>,
    pub skipped_cooling_slots: Vec<String>,
    pub fallback_chain: Vec<ExecutionSlot>,
}

/// Server push event emitted when SmartTiered (mid-write) or ManualOnly pauses a failed run
/// and offers a 1-click Live Context Spine handoff to the next healthy slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailoverOfferEvent {
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    pub from_slot: ExecutionSlot,
    pub suggested_slot: ExecutionSlot,
    pub failure_kind: ExecutionFailureKind,
    pub reason: String,
    pub changed_files_count: usize,
    pub prompt: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub daemon_version: String,
    pub protocol_version: u32,
    pub pid: u32,
    pub socket_path: String,
    pub ws_url: Option<String>,
    pub db_path: String,
    pub uptime_secs: u64,
    pub active_runs: usize,
    pub pending_approvals: usize,
    #[serde(default)]
    pub unread_activity: usize,
    #[serde(default)]
    pub latest_event_seq: u64,
    pub ready_agents: usize,
}

// ---------------------------------------------------------------------------
// MCP Capability Hub Domain Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransportKind {
    #[default]
    Stdio,
    StreamableHttp,
    Sse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpInstancePolicy {
    Global,
    #[default]
    Workspace,
    PerRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpApprovalPolicy {
    #[default]
    Auto,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpCapabilityScope {
    #[default]
    Global,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSourceKind {
    #[default]
    Manual,
    PastedJson,
    Imported,
    ProjectFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySyncState {
    #[default]
    LegatoOnly,
    NativeOnly,
    BothSynced,
    BothDiverged,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolPolicy {
    #[serde(default = "default_mcp_tool_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub approval: McpApprovalPolicy,
}

const fn default_mcp_tool_enabled() -> bool {
    true
}

impl Default for McpToolPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            approval: McpApprovalPolicy::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
}

fn default_empty_schema_json() -> String {
    "{}".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResourceInfo {
    pub uri: String,
    pub namespaced_uri: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPromptInfo {
    pub name: String,
    pub namespaced_name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// Safe public view of a managed MCP server (all secret env/header/OAuth values stay in vault).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAuditLogEntry {
    pub id: String,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpReferenceWarning {
    pub workflow_id: String,
    pub workflow_name: String,
    pub matched_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpDetectedNativeEntry {
    pub name: String,
    pub harness_id: String,
    pub source_path: String,
    pub is_project_level: bool,
    pub sync_state: CapabilitySyncState,
    pub legato_server_id: Option<String>,
    pub draft: McpParsedDraft,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpOAuthSessionView {
    pub server_id: String,
    pub session_id: String,
    pub status: McpOAuthStatus,
    pub authorize_url: Option<String>,
    pub callback_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpBridgeNotificationEvent {
    pub run_token: String,
    pub notification: serde_json::Value,
}

// ---------------------------------------------------------------------------
// Skill Capability Hub & Unified Capability Detection/Import Domain Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityKind {
    Mcp,
    Skill,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityConflictAction {
    #[default]
    UpdateLegato,
    KeepCurrent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillScriptInfo {
    pub relative_path: String,
    pub absolute_path: String,
    pub kind: String,
    pub size_bytes: u64,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFileEntry {
    pub relative_path: String,
    pub absolute_path: String,
    pub size_bytes: u64,
    pub is_script: bool,
    pub is_binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillValidationIssue {
    pub severity: String,
    #[serde(default)]
    pub field: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRevisionView {
    pub revision_id: String,
    pub created_at: i64,
    pub note: String,
    pub content_hash: String,
    #[serde(default)]
    pub source_commit: Option<String>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReferenceWarning {
    pub workflow_id: String,
    pub workflow_name: String,
    pub matched_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    pub validation_warnings: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_skill_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
