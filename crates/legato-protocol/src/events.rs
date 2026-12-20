use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AgentAuthEvent, AgentInfo, AttentionItem, AttentionMessage, DaemonStatus, FailoverOfferEvent,
    GatewayStatus, HandoffReceipt, McpBridgeNotificationEvent, McpOAuthSessionView, McpServerView,
    MemoryItem, MemoryUpdatedEvent, Message, Patch, Run, RunNode, SetupEvent, SetupPtyOutputEvent,
    SkillView, TerminalBlock, TerminalOutputEvent, Thread,
};

/// Unidirectional server -> client real-time push event (zero polling).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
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
    #[serde(rename = "mcp_oauth_updated")]
    McpOAuthUpdated(McpOAuthSessionView),
    McpBridgeNotification(McpBridgeNotificationEvent),
    SkillStateChanged(SkillView),
    MemorySuggested(MemoryItem),
    MemoryUpdated(MemoryUpdatedEvent),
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
