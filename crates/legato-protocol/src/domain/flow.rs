use crate::domain::DrawingOptions;
use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use super::patch::VerificationStatus;
use super::thread::{AgentSelection, EntityReference, NodeKind, RunShape};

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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub blocked_reason: Option<String>,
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
    PlanUpdated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunActivityEvent {
    pub id: String,
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_count: Option<u32>,
    pub kind: RunActivityKind,
    pub label: String,
    /// Short display title supplied by the tool caller. The label retains the tool name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_title: Option<String>,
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
    #[serde(default)]
    pub board_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<DrawingOptions>,
    pub id: String,
    #[serde(default)]
    pub user_input: Option<String>,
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

impl WorktreeLeaseStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Adopted | Self::Discarded | Self::Cleaned)
    }
}

fn default_lease_epoch_one() -> i64 {
    1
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
    #[serde(default = "default_lease_epoch_one")]
    pub lease_epoch: i64,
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

// ---------------------------------------------------------------------------
// Wave 2 Domain: 4-Outcome Steer, Turn Diff, Walkthrough, Quick Review, Judge,
// Spotlight Mirror, Auditable Context Receipts & Interactive OSC-133 Blocks
// ---------------------------------------------------------------------------

/// Four-outcome race-free mid-run steer delivery classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SteerOutcome {
    #[default]
    InjectedLive,
    QueuedNextTurn,
    QueuedBecauseCompacting,
    RunFinished,
}

/// Diff inspection scope: single-turn private Git Ref snapshot vs entire working session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum TurnDiffScope {
    #[default]
    Turn,
    Session,
}

/// One ordered narrative stop inside a `Changes Walkthrough`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WalkthroughStop {
    pub index: u32,
    pub file_path: String,
    #[serde(default)]
    pub hunk_id: Option<String>,
    pub title: String,
    pub explanation: String,
    #[serde(default)]
    pub risk_note: Option<String>,
}

/// Leftover verification / cleanup item surfaced at the end of a change or Compare run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct FinishItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub file_path: Option<String>,
    pub severity: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchWalkthroughResult {
    pub patch_id: String,
    pub summary: String,
    #[serde(default)]
    pub stops: Vec<WalkthroughStop>,
    #[serde(default)]
    pub finish_items: Vec<FinishItem>,
    pub generated_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct QuickReviewIssue {
    pub id: String,
    pub file_path: String,
    pub line: u32,
    pub severity: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub suggested_fix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct QuickReviewResult {
    pub target_id: String,
    pub summary: String,
    #[serde(default)]
    pub issues: Vec<QuickReviewIssue>,
    #[serde(default)]
    pub finish_items: Vec<FinishItem>,
    pub generated_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CompareJudgeCandidate {
    pub node_id: String,
    pub label: String,
    pub agent_id: String,
    pub confidence_score: u8,
    pub verdict: String,
    #[serde(default)]
    pub strengths: Vec<String>,
    #[serde(default)]
    pub risks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct CompareJudgeResult {
    pub run_id: String,
    #[serde(default)]
    pub recommended_node_id: Option<String>,
    pub rationale: String,
    #[serde(default)]
    pub candidates: Vec<CompareJudgeCandidate>,
    #[serde(default)]
    pub finish_items: Vec<FinishItem>,
    pub generated_by: String,
}

/// Active state of an opt-in Worktree Spotlight mirror projected onto the main workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct SpotlightStatus {
    pub active: bool,
    pub workspace_id: String,
    #[serde(default)]
    pub lease_id: Option<String>,
    #[serde(default)]
    pub source_worktree_path: Option<String>,
    #[serde(default)]
    pub source_label: Option<String>,
    #[serde(default)]
    pub mirrored_files: usize,
    #[serde(default)]
    pub backup_ref: Option<String>,
    #[serde(default)]
    pub enabled_at: Option<i64>,
}

/// Full auditable context receipt persisted on every run for "Inspect Full Context".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ContextReceiptDetail {
    pub id: String,
    pub run_id: String,
    #[serde(default)]
    pub node_id: Option<String>,
    pub thread_id: String,
    pub agent_id: String,
    pub mode: String,
    pub included_count: usize,
    pub total_count: usize,
    pub truncated_count: usize,
    pub prompt_tokens_est: usize,
    pub injected_markdown: String,
    #[serde(default)]
    pub activated_skills: Vec<String>,
    #[serde(default)]
    pub prioritized_mcps: Vec<String>,
    pub created_at: i64,
}

/// Interactive command block parsed from OSC-133 shell integration inside an active PTY.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct OscTerminalBlock {
    pub id: String,
    pub session_id: String,
    pub command: String,
    pub output: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    pub started_at: i64,
    #[serde(default)]
    pub finished_at: Option<i64>,
}

// ---------------------------------------------------------------------------
// Wave 3 Domain: Cross-Harness Sub-Run Delegation, Session Goals & Plan Comments
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SubRunDelegateMode {
    #[default]
    Review,
    Plan,
    Delegate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SubRunDelegateStatus {
    #[default]
    Queued,
    Running,
    WaitingUser,
    Succeeded,
    Failed,
    Cancelled,
}

/// One live or completed in-turn cross-harness sub-run spawned via `legato_delegate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SubRunDelegateRecord {
    pub id: String,
    pub parent_run_id: String,
    pub thread_id: String,
    pub agent_id: String,
    #[serde(default)]
    pub model: Option<String>,
    pub mode: SubRunDelegateMode,
    pub prompt: String,
    pub depth: u8,
    pub permission_ceiling: super::workspace::PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_tier: Option<super::workspace::PermissionRiskTier>,
    pub status: SubRunDelegateStatus,
    #[serde(default)]
    pub output_preview: String,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum SessionGoalStatus {
    #[default]
    Active,
    Done,
    Blocked,
    Paused,
    Cancelled,
}

/// Optional bounded autonomous goal loop attached to a thread (45s silence patrol via SmallModel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SessionGoalConfig {
    pub id: String,
    pub thread_id: String,
    pub goal_md: String,
    pub max_turns: u32,
    pub turns_used: u32,
    pub max_tokens: u64,
    pub tokens_used: u64,
    pub silence_check_secs: u64,
    pub status: SessionGoalStatus,
    #[serde(default)]
    pub last_verdict: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Inline review comment anchored to a line inside a Markdown plan artifact (RPI workflow).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PlanInlineComment {
    pub id: String,
    pub run_id: String,
    pub node_id: String,
    pub line: u32,
    #[serde(default)]
    pub quote: String,
    pub comment: String,
    #[serde(default)]
    pub resolved: bool,
    pub created_at: i64,
}
