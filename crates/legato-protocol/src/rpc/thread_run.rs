use crate::domain::DrawingOptions;
use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AgentSelection, AttentionItem, ContextReceiptDetail, DiscussionRoom, EntityReference,
    ExecutionSlot, FilePatchPick, FuseStrategy, HunkMixPick, IntentSuggestion, IsolationMode,
    Message, MessageSearchHit, NodeArtifact, NodeStatus, Patch, PatchApplyMode, PermissionMode,
    PlanInlineComment, QueuedThreadMessage, RollbackMode, RoomMessage, Run, RunNode, RunShape,
    RunStatus, SessionGoalConfig, SteerOutcome, SubRunDelegateRecord, Thread, ThreadLedger,
    WorkflowRecord, WorkflowTemplate, WorkspaceMode, WorktreeLeaseRecord,
};
use crate::workflow::{WorkflowDef, WorkflowValidation};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadCreateParams {
    pub workspace_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    pub title: String,
    /// Only ordinary chats with a temporary display name opt into auto-titling.
    #[serde(default)]
    pub title_is_placeholder: bool,
    #[serde(default)]
    pub mode: WorkspaceMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadRenameParams {
    pub thread_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct ThreadListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadListResult {
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadPreviewWatchParams {
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadPreviewListParams {
    pub thread_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadPreviewListResult {
    pub previews: Vec<ThreadPreview>,
}

/// One lightweight row per nonempty thread. No assembled prompt or transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadPreview {
    pub thread_id: String,
    pub run_id: Option<String>,
    pub run_epoch: i64,
    pub last_user_message: Option<String>,
    pub stage_summary: Option<String>,
    pub status: RunStatus,
    pub agent_id: Option<String>,
    pub current_action: Option<String>,
    pub waiting_question: Option<String>,
    pub waiting_since: Option<i64>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGetParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct ThreadSnapshot {
    pub thread: Thread,
    pub messages: Vec<Message>,
    pub runs: Vec<Run>,
    pub nodes: Vec<RunNode>,
    pub patches: Vec<Patch>,
    pub attention_items: Vec<AttentionItem>,
    #[serde(default)]
    pub ledger: Option<ThreadLedger>,
    #[serde(default)]
    pub discussions: Vec<DiscussionRoom>,
    #[serde(default)]
    pub worktree_leases: Vec<WorktreeLeaseRecord>,
    #[serde(default)]
    pub queued_messages: Vec<QueuedThreadMessage>,
    #[serde(default)]
    pub node_artifacts: Vec<NodeArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadSearchParams {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadSearchResult {
    pub hits: Vec<MessageSearchHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct RunStartParams {
    /// Captured when the composer sends a new turn. Omitted by ordinary clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<DrawingOptions>,
    pub thread_id: String,
    pub prompt: String,
    /// Clean composer text for each turn (legacy field name). Only the first can generate a title.
    /// An absent value must never be replaced with the assembled prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_input: Option<String>,
    pub shape: RunShape,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
    #[serde(default)]
    pub isolation_mode: IsolationMode,
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_permission: Option<crate::domain::NativePermissionSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_risk_assist: Option<bool>,
    #[serde(default)]
    pub workflow_yaml: Option<String>,
    #[serde(default)]
    pub workflow_def_id: Option<String>,
    #[serde(default)]
    pub references: Vec<EntityReference>,
    #[serde(default)]
    pub excluded_memory_ids: Vec<String>,
    #[serde(default)]
    pub sandbox_auto_allow: Option<bool>,
    #[serde(default)]
    pub auto_verify: Option<bool>,
    #[serde(default)]
    pub verify_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct RunStartResult {
    pub run: Run,
    pub nodes: Vec<RunNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunResumeParams {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunCancelParams {
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunCancelResult {
    pub run_id: String,
    pub status: RunStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowValidateParams {
    pub yaml_source: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowValidateResult {
    pub parsed: Option<WorkflowDef>,
    pub validation: WorkflowValidation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowListResult {
    pub workflows: Vec<WorkflowRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct WorkflowTemplatesParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowTemplatesResult {
    pub templates: Vec<WorkflowTemplate>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRenderYamlParams {
    pub workflow: WorkflowDef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRenderYamlResult {
    pub yaml_source: String,
    pub validation: WorkflowValidation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowSaveRepoParams {
    pub workspace_id: String,
    pub slug: String,
    pub yaml_source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowSaveRepoResult {
    pub rel_path: String,
    pub workflow: WorkflowDef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunCrossDiscussParams {
    pub source_run_id: String,
    #[serde(default)]
    pub focus_prompt: Option<String>,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunInviteAgentParams {
    pub source_run_id: String,
    pub agent: AgentSelection,
    #[serde(default)]
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunFuseParams {
    pub source_run_id: String,
    pub strategy: FuseStrategy,
    #[serde(default)]
    pub adopt_patch_id: Option<String>,
    #[serde(default)]
    pub adopt_node_id: Option<String>,
    #[serde(default)]
    pub file_picks: Vec<FilePatchPick>,
    #[serde(default)]
    pub hunk_picks: Vec<HunkMixPick>,
    #[serde(default)]
    pub verify_before_apply: Option<bool>,
    #[serde(default)]
    pub synthesizer: Option<AgentSelection>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub apply_immediately: bool,
}

impl Default for RunFuseParams {
    fn default() -> Self {
        Self {
            source_run_id: String::new(),
            strategy: FuseStrategy::AdoptCandidate,
            adopt_patch_id: None,
            adopt_node_id: None,
            file_picks: Vec::new(),
            hunk_picks: Vec::new(),
            verify_before_apply: None,
            synthesizer: None,
            instructions: None,
            apply_immediately: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct RunFuseResult {
    pub strategy: FuseStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStartResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply_mode: Option<PatchApplyMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_log: Option<String>,
}

/// Summary of a node status change (used in tests and lightweight clients).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct NodeStatusSummary {
    pub node_id: String,
    pub status: NodeStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunHandoffContinueParams {
    pub run_id: String,
    pub target_slot: ExecutionSlot,
}

// ---------------------------------------------------------------------------
// Single Flow: Steer, Silent Queue, 3-State Rollback & Thread Ledger RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSteerParams {
    pub run_id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSteerResult {
    pub run_id: String,
    pub delivered_live: bool,
    pub mode_label: String,
    #[serde(default)]
    pub outcome: SteerOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueMessageParams {
    /// Captured when the composer sends a new turn. Omitted by ordinary clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing: Option<DrawingOptions>,
    pub thread_id: String,
    #[serde(default)]
    pub user_input: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub agents: Vec<AgentSelection>,
    #[serde(default)]
    pub references: Vec<EntityReference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueUpdateParams {
    pub id: String,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub promote_to_steer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueDeleteResult {
    pub deleted: bool,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadRollbackParams {
    pub thread_id: String,
    pub target_run_id: String,
    pub mode: RollbackMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ExternalSideEffectStatus {
    Pending,
    Completed,
    Failed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ExternalSideEffect {
    pub idempotency_key: String,
    pub run_id: Option<String>,
    pub node_id: Option<String>,
    pub attempt_epoch: i64,
    pub op: String,
    pub call_seq: i64,
    pub summary: String,
    pub status: ExternalSideEffectStatus,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadRollbackPreviewResult {
    pub thread_id: String,
    pub target_run_id: String,
    pub mode: RollbackMode,
    pub irreversible_side_effects: Vec<ExternalSideEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadRollbackResult {
    pub mode: RollbackMode,
    pub thread_id: String,
    #[serde(default)]
    pub forked_thread_id: Option<String>,
    pub restored_files: usize,
    pub removed_files: usize,
    pub invalidated_bindings: usize,
    #[serde(default)]
    pub ledger_rev: Option<i64>,
    #[serde(default)]
    pub irreversible_side_effects: Vec<ExternalSideEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadLedgerGetParams {
    pub thread_id: String,
    #[serde(default)]
    pub rev: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadLedgerGetResult {
    pub ledger: Option<ThreadLedger>,
}

// ---------------------------------------------------------------------------
// Discuss Room RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionGetParams {
    pub room_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionDetailResult {
    pub room: DiscussionRoom,
    pub messages: Vec<RoomMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionInterjectParams {
    pub room_id: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionConvergeParams {
    pub room_id: String,
    #[serde(default)]
    pub extra_rounds: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionDecideTradeoffParams {
    pub room_id: String,
    pub tradeoff_id: String,
    pub option_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiscussionAddParticipantParams {
    pub room_id: String,
    pub agent: AgentSelection,
}

// ---------------------------------------------------------------------------
// Compare Escalation (G1), Discard, Reverify & Staging Rebase RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunEscalateCompareParams {
    pub source_run_id: String,
    pub challenger_agents: Vec<AgentSelection>,
    #[serde(default)]
    pub auto_verify: Option<bool>,
    #[serde(default)]
    pub verify_command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDiscardCompareParams {
    pub source_run_id: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDiscardCompareResult {
    pub source_run_id: String,
    pub cleaned_leases: usize,
    pub recorded_lesson: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunReverifyCompareParams {
    pub lease_id: String,
    #[serde(default)]
    pub command: Option<String>,
}

// ---------------------------------------------------------------------------
// Workflow Living Plan, Resume, Delete & Intent Analysis RPCs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowPlanParams {
    pub thread_id: String,
    pub prompt: String,
    #[serde(default)]
    pub existing_yaml: Option<String>,
    #[serde(default)]
    pub existing_plan_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowResumeParams {
    pub run_id: String,
    pub from_node_key: String,
    #[serde(default)]
    pub override_prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowDeleteParams {
    pub workflow_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct IntentAnalyzeParams {
    pub thread_id: String,
    pub prompt: String,
    #[serde(default)]
    pub current_agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct IntentAnalyzeResult {
    pub suggestion: Option<IntentSuggestion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueReorderParams {
    pub thread_id: String,
    pub ordered_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadQueueReorderResult {
    pub thread_id: String,
    pub items: Vec<QueuedThreadMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadContextReceiptParams {
    pub thread_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadContextReceiptResult {
    #[serde(default)]
    pub receipt: Option<ContextReceiptDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadSummarizeContinueParams {
    pub thread_id: String,
    #[serde(default)]
    pub target_agent_id: Option<String>,
    #[serde(default)]
    pub token_budget: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadSummarizeContinueResult {
    pub new_thread: Thread,
    pub handoff_summary_md: String,
    pub source_thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunCompareJudgeParams {
    pub source_run_id: String,
}

// ---------------------------------------------------------------------------
// Wave 3 RPCs: Sub-Runs, DAG Rework / Borrow, RPI Plan Comments, Session Goals & Wait
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunsParams {
    #[serde(default)]
    pub parent_run_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunsResult {
    pub subruns: Vec<SubRunDelegateRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunSteerParams {
    pub subrun_id: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunSteerResult {
    pub subrun_id: String,
    pub accepted: bool,
    pub outcome: SteerOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunCancelParams {
    pub subrun_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunSubrunCancelResult {
    pub subrun_id: String,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDagReworkParams {
    pub run_id: String,
    pub target_node_key: String,
    #[serde(default)]
    pub feedback: Option<String>,
    #[serde(default = "default_rollback_before_rework")]
    pub rollback_workspace: bool,
}

const fn default_rollback_before_rework() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDagBorrowParams {
    pub run_id: String,
    #[serde(default)]
    pub node_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDagBorrowResult {
    pub run_id: String,
    pub thread_id: String,
    pub worktree_path: Option<String>,
    pub paused_node_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDagResumeAfterChatParams {
    pub run_id: String,
    pub from_node_key: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunPlanCommentAddParams {
    pub run_id: String,
    pub node_id: String,
    pub line: u32,
    #[serde(default)]
    pub quote: String,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunPlanCommentsListParams {
    pub run_id: String,
    #[serde(default)]
    pub node_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunPlanCommentsListResult {
    pub comments: Vec<PlanInlineComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRpiTemplateParams {
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRpiTemplateResult {
    pub yaml_source: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGoalSetParams {
    pub thread_id: String,
    pub goal_md: String,
    /// Omit to use the goal itself. An explicit empty list clears previous criteria.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<Vec<String>>,
    #[serde(default = "default_goal_max_turns")]
    pub max_turns: u32,
    #[serde(default = "default_goal_max_tokens")]
    pub max_tokens: u64,
    #[serde(default = "default_goal_silence_secs")]
    pub silence_check_secs: u64,
}

const fn default_goal_max_turns() -> u32 {
    8
}

const fn default_goal_max_tokens() -> u64 {
    250_000
}

const fn default_goal_silence_secs() -> u64 {
    45
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGoalGetParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGoalGetResult {
    #[serde(default)]
    pub goal: Option<SessionGoalConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGoalStopParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ThreadGoalStopResult {
    pub stopped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunWaitParams {
    pub run_id: String,
    /// `"done"` (default) or `"blocked"` (returns early on pending attention item).
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunWaitResult {
    pub run: Run,
    pub timed_out: bool,
    #[serde(default)]
    pub blocked_attention_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct WorktreeListLeasesParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorktreeListLeasesResult {
    pub leases: Vec<WorktreeLeaseRecord>,
}
