use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AgentAuthEvent, AgentInfo, AttentionItem, AttentionMessage, BudgetIncident, DaemonStatus,
    DiscussionRoom, DreamingReport, FailoverOfferEvent, GatewayStatus, HandoffReceipt,
    McpBridgeNotificationEvent, McpOAuthSessionView, McpServerView, MemoryItem, MemoryUpdatedEvent,
    Message, NodeArtifact, OscTerminalBlock, Patch, RateLimitHold, ResourceGuardSnapshot,
    RoomMessage, Run, RunActivityEvent, RunNode, SessionGoalConfig, SetupEvent,
    SetupPtyOutputEvent, SkillView, SpotlightStatus, SubRunDelegateRecord, TerminalBlock,
    TerminalOutputEvent, Thread, ThreadLedger, ThreadQueueEvent, WorktreeLeaseRecord,
};

/// Unidirectional server -> client real-time push event (zero polling).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PushEvent {
    DaemonStatus(DaemonStatus),
    ThreadUpdated(Thread),
    ThreadStageSummaryChanged(crate::domain::ThreadStageSummaryChanged),
    MessageCreated(Message),
    RunBoardChanged(crate::BoardView),
    RunUpdated(Run),
    RunNodeUpdated(RunNode),
    RunDelta(RunDeltaEvent),
    RunActivity(RunActivityEvent),
    ThreadLedgerUpdated(ThreadLedger),
    DiscussionUpdated(DiscussionRoom),
    RoomMessageCreated(RoomMessage),
    WorktreeLeaseUpdated(WorktreeLeaseRecord),
    NodeArtifactCreated(NodeArtifact),
    ThreadQueueUpdated(ThreadQueueEvent),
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
    #[serde(rename = "mcp_oauth_updated")]
    McpOAuthUpdated(McpOAuthSessionView),
    McpBridgeNotification(McpBridgeNotificationEvent),
    SkillStateChanged(SkillView),
    MemorySuggested(MemoryItem),
    MemoryAutoSaved(MemoryItem),
    MemoryUpdated(MemoryUpdatedEvent),
    MemoryDreamingCompleted(DreamingReport),
    PtyBlockCompleted(OscTerminalBlock),
    SpotlightChanged(SpotlightStatus),
    SubRunUpdated(SubRunDelegateRecord),
    BudgetAlert(BudgetIncident),
    SessionGoalUpdated(SessionGoalConfig),
    ResourceGuardUpdated(ResourceGuardSnapshot),
    RateLimitHoldUpdated(RateLimitHold),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunDeltaEvent {
    pub run_id: String,
    pub node_id: String,
    pub thread_id: String,
    pub agent_id: Option<String>,
    pub chunk: String,
    pub done: bool,
}
