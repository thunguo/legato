use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use super::thread::{AgentSelection, EntityReference, NodeKind, RunShape};
use super::patch::VerificationStatus;

/// Scope isolation for `native_bindings` so discussions, compare branches, and workflow nodes
/// NEVER overwrite the thread's `main` native CLI session binding (G6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum BindingScopeKind {
    #[default]
    Main,
    Discuss,
    Compare,
    Workflow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LedgerDecision {
    pub id: String,
    pub title: String,
    pub rationale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_run_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LedgerConstraint {
    pub id: String,
    pub rule: String,
    #[serde(default)]
    pub negative_lesson: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_run_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LedgerAnchor {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct WorkspaceFingerprint {
    #[serde(default)]
    pub git_head: Option<String>,
    #[serde(default)]
    pub dirty_hash: String,
    #[serde(default)]
    pub dirty_files: Vec<String>,
}

/// Layer 1: Git-style versioned working memory ledger scoped strictly to a single thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadLedger {
    pub thread_id: String,
    pub rev: i64,
    #[serde(default)]
    pub parent_rev: Option<i64>,
    #[serde(default)]
    pub source_run_id: Option<String>,
    #[serde(default)]
    pub source_shape: Option<RunShape>,
    pub goal_md: String,
    #[serde(default)]
    pub decisions: Vec<LedgerDecision>,
    #[serde(default)]
    pub constraints: Vec<LedgerConstraint>,
    #[serde(default)]
    pub verified_anchors: Vec<LedgerAnchor>,
    #[serde(default)]
    pub changes_digest: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub workspace_fingerprint: Option<WorkspaceFingerprint>,
    pub created_at: i64,
}

/// Normalized structured live activity events streamed across all 4 protocol bridges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RunActivityKind {
    ThinkingDelta,
    ToolStarted,
    ToolOutputDelta,
    ToolFinished,
    FileChanged,
    SandboxAutoAllowed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunActivityEvent {
    pub id: String,
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub kind: RunActivityKind,
    pub label: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub additions: Option<u32>,
    #[serde(default)]
    pub deletions: Option<u32>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum QueuedMessageStatus {
    #[default]
    Queued,
    PromotedToSteer,
    Dispatched,
    Cancelled,
}

/// Silent message queued via Enter while a Single run is in progress (D7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct QueuedThreadMessage {
    pub id: String,
    pub thread_id: String,
    pub prompt: String,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
    #[serde(default)]
    pub references: Vec<EntityReference>,
    pub status: QueuedMessageStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueEvent {
    pub thread_id: String,
    pub items: Vec<QueuedThreadMessage>,
}

/// Three-state turn rollback granularity (D13 / G9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RollbackMode {
    CodeAndChat,
    CodeOnlyKeepMemory,
    ForkThread,
}

// ---------------------------------------------------------------------------
// Discuss Room Domain (Shared Room Bus + Claims Board + DecisionPacket)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum DiscussionRoomStatus {
    #[default]
    Running,
    AwaitingDecision,
    Settled,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RoomSenderKind {
    Moderator,
    Participant,
    Human,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RoomReactionKind {
    Open,
    Interject,
    Rebuttal,
    Evidence,
    Converge,
    HumanPreempt,
    PassBadge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ClaimStatus {
    Consensus,
    ActiveDispute,
    Refuted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ClaimEntry {
    pub id: String,
    pub text: String,
    pub status: ClaimStatus,
    #[serde(default)]
    pub proponent_agent_id: Option<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub round_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct ClaimsBoard {
    #[serde(default)]
    pub entries: Vec<ClaimEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TradeoffOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub evidence: String,
    pub cost: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct OpenTradeoff {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub options: Vec<TradeoffOption>,
    #[serde(default)]
    pub chosen_option_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct DecisionPacket {
    pub summary_md: String,
    #[serde(default)]
    pub consensus: Vec<String>,
    #[serde(default)]
    pub open_tradeoffs: Vec<OpenTradeoff>,
    #[serde(default)]
    pub rejected_pitfalls: Vec<String>,
    #[serde(default)]
    pub evidence_anchors: Vec<String>,
    #[serde(default)]
    pub recommended_next_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionRoom {
    pub id: String,
    pub thread_id: String,
    pub run_id: String,
    pub moderator_agent_id: String,
    #[serde(default)]
    pub participants: Vec<String>,
    pub topic: String,
    #[serde(default)]
    pub source_patch_id: Option<String>,
    #[serde(default)]
    pub parked_compare_run_id: Option<String>,
    #[serde(default)]
    pub claims_board: ClaimsBoard,
    #[serde(default)]
    pub decision_packet: Option<DecisionPacket>,
    pub status: DiscussionRoomStatus,
    #[serde(default)]
    pub round_count: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RoomMessage {
    pub id: String,
    pub room_id: String,
    pub seq: i64,
    pub sender_kind: RoomSenderKind,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub reply_to_msg_id: Option<String>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    pub reaction_kind: RoomReactionKind,
    pub content_md: String,
    pub created_at: i64,
}

// ---------------------------------------------------------------------------
// Compare Worktree Lease, Hunk Mix & Elastic Patch Apply Domain
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum WorktreeLeaseStatus {
    #[default]
    Running,
    AwaitingDecision,
    ParkedInDiscuss,
    Fusing,
    Adopted,
    Discarded,
    Cleaned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorktreeLeaseRecord {
    pub id: String,
    pub thread_id: String,
    pub run_id: String,
    #[serde(default)]
    pub node_id: Option<String>,
    pub repo_root: String,
    pub worktree_path: String,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub base_snapshot_id: Option<String>,
    pub status: WorktreeLeaseStatus,
    pub verify_status: VerificationStatus,
    #[serde(default)]
    pub verify_command: Option<String>,
    #[serde(default)]
    pub verify_log: Option<String>,
    #[serde(default)]
    pub strategy_summary: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct HunkMixPick {
    pub patch_id: String,
    pub file_path: String,
    #[serde(default)]
    pub hunk_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum PatchApplyMode {
    Clean,
    ThreeWay,
    StagingRebase,
}

// ---------------------------------------------------------------------------
// Workflow NodeArtifact, Living Plan & Intent Suggestion Domain
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum NodeVerdict {
    #[default]
    Pass,
    Fail,
    NeedsHuman,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct NodeArtifact {
    pub id: String,
    pub run_id: String,
    pub node_id: String,
    pub node_key: String,
    pub attempt: u32,
    pub verdict: NodeVerdict,
    pub summary_md: String,
    #[serde(default)]
    pub patch_id: Option<String>,
    #[serde(default)]
    pub worktree_commit_sha: Option<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub stdout_tail: String,
    #[serde(default)]
    pub stderr_tail: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub structured_json: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LivingPlanStep {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub gate_prompt: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub on_fail_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct LivingPlanDraft {
    pub id: String,
    pub thread_id: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub steps: Vec<LivingPlanStep>,
    pub yaml_source: String,
    #[serde(default)]
    pub based_on_habit: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct IntentSuggestion {
    pub suggested_shape: RunShape,
    pub confidence: f64,
    pub reason: String,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
    #[serde(default)]
    pub habit_memory_id: Option<String>,
    #[serde(default)]
    pub plan_draft: Option<LivingPlanDraft>,
}
