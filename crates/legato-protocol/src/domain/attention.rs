use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

/// All Attention Bus inbox item kinds (blocking actionable items + non-blocking activity feed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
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
    RunInterrupted,
    RunCompleted,
    RunFailed,
    HandoffDone,
}

impl AttentionKind {
    #[must_use]
    pub const fn is_blocking(self) -> bool {
        !matches!(
            self,
            Self::RunInterrupted | Self::RunCompleted | Self::RunFailed | Self::HandoffDone
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionLane {
    Actionable,
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionDeliveryState {
    #[default]
    None,
    Queued,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSummaryState {
    #[default]
    None,
    Summarizing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionSummaryOutcome {
    Succeeded,
    Partial,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionAskMode {
    Bypass,
    Queued,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum NoteDeliveryMode {
    #[default]
    None,
    InlineWithResponse,
    QueuedAsNextMessage,
}

/// Structured selectable option presented by an `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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

/// Explicit three-axis status separating user input, review wait, rate limits, and unknown states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum AttentionAxisState {
    #[default]
    InputRequired,
    AwaitingReview,
    LimitReached,
    Unknown,
}

/// Structured exit-plan transition action when approving a plan gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ExitPlanAction {
    ApproveKeepMode,
    ApproveSwitchSmart,
    ApproveSwitchAuto,
    RequestRevision,
}

/// Deterministic + model-assisted risk classification for commands, file paths, and tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RiskTier {
    #[default]
    Read,
    Write,
    Destructive,
}

/// Structured result produced by the L0 `RiskAnalyzer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RiskEvaluation {
    pub tier: RiskTier,
    /// When `true`, even `PermissionMode::Auto` MUST route to human approval (hard blacklist / sensitive path).
    pub hard_blocked: bool,
    #[serde(default)]
    pub matched_rule: Option<String>,
    #[serde(default)]
    pub sensitive_path_hit: Option<String>,
    pub rationale: String,
}

/// Persisted user decision on a blocking `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
    /// Optional edited shell command overriding the proposed command inside a permission card.
    #[serde(default)]
    pub command_override: Option<String>,
    /// Optional structured transition action when approving or sending back a plan gate.
    #[serde(default)]
    pub exit_plan_action: Option<ExitPlanAction>,
}

/// One follow-up ask Q&A exchange attached to an `AttentionItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
    #[serde(default)]
    pub seen_at: Option<i64>,
    #[serde(default)]
    pub axis_state: Option<AttentionAxisState>,
    #[serde(default)]
    pub run_duration_ms: Option<u64>,
    #[serde(default)]
    pub tool_calls_count: Option<u32>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub messages: Vec<AttentionMessage>,
}
