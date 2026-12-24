use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use super::orchestration::AgentBinding;
use super::workspace::{IsolationMode, WorkspaceMode};

/// Polymorphic execution shape of a `Run`.
///
/// One unified Run model covers Single Agent, Cross-Discussion, Multi-Model
/// Comparison, and Declarative DAG workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RunShape {
    #[default]
    Single,
    Discuss,
    Compare,
    Dag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    #[default]
    Queued,
    Running,
    WaitingApproval,
    Interrupted,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

fn default_epoch_one() -> i64 {
    1
}

/// Polymorphic node kinds in Legato v2's declarative DAG model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Agent,
    Command,
    Gate,
    Discuss,
    Compare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    #[default]
    Pending,
    Running,
    WaitingApproval,
    Interrupted,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
    Tool,
}

/// Explicit and pre-migration titles are protected from background updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    Placeholder,
    Generated,
    #[default]
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadStageSummaryChanged {
    pub thread_id: String,
    pub run_id: String,
}

/// Core Concept 2: Thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct Thread {
    pub id: String,
    pub workspace_id: String,
    pub project_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub title_source: TitleSource,
    pub mode: WorkspaceMode,
    pub pinned: bool,
    pub archived: bool,
    pub active_run_id: Option<String>,
    #[serde(default)]
    pub active_run_epoch: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Live admission state of a queued run. Positions start at one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunWaitingReason {
    WaitingConcurrencySlot { position: u32, limit: u32 },
    WaitingCooldown { slot_key: String, reset_at_ms: i64 },
}

/// Captured once per interrupted generation. Branches keep independent worktrees and sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct NodeResumeCheckpoint {
    pub node_key: String,
    pub worktree_path: Option<String>,
    pub partial_diff_blob_hash: Option<String>,
    pub native_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunResumeCheckpoint {
    pub run_id: String,
    pub run_epoch: i64,
    pub worktree_path: Option<String>,
    pub partial_diff_blob_hash: Option<String>,
    pub native_session_id: Option<String>,
    pub interrupted_node_keys: Vec<String>,
    pub nodes: Vec<NodeResumeCheckpoint>,
}

/// Core Concept 3: Polymorphic Run (`single | discuss | compare | dag`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct Run {
    pub id: String,
    pub thread_id: String,
    pub shape: RunShape,
    pub status: RunStatus,
    #[serde(default = "default_epoch_one")]
    pub run_epoch: i64,
    #[serde(default)]
    pub waiting_reason: Option<RunWaitingReason>,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct RunNode {
    pub id: String,
    pub run_id: String,
    pub node_key: String,
    pub kind: NodeKind,
    pub label: String,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    pub status: NodeStatus,
    #[serde(default = "default_epoch_one")]
    pub attempt_epoch: i64,
    /// Automatic retries charged to this failing command, across resumes.
    #[serde(default)]
    pub retry_count: u32,
    /// DAG dispatches, independent of cancellation and provider failover epochs.
    #[serde(default)]
    pub attempt_count: u32,
    /// Latest self-heal instructions routed to this repair target.
    #[serde(default)]
    pub last_retry_feedback: Option<String>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MessageSearchHit {
    pub message_id: String,
    pub thread_id: String,
    pub thread_title: String,
    pub snippet: String,
    pub created_at: i64,
}

/// Stored declarative workflow definition (with optional cron schedule).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    HotResume,
    CrossAgentPacket,
    Fresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    File,
    Thread,
    Patch,
    Rule,
}

/// Explicitly selected `@` entity chip attached by the user in the Composer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct EntityReference {
    pub kind: ReferenceKind,
    pub id: String,
    pub label: String,
}

/// Live Context Spine receipt emitted when preparing hot resume or cross-agent handoff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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

/// Built-in or repository-stored declarative workflow template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source: String,
    pub rel_path: Option<String>,
    pub yaml_source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum FuseStrategy {
    AdoptCandidate,
    MixByFile,
    MixByHunk,
    AgentSynthesize,
    DiscardAll,
}

/// Agent + optional model, reasoning effort, discussion role tag, binding override,
/// and per-agent native permission selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_permission: Option<super::workspace::NativePermissionSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_risk_assist: Option<bool>,
}
