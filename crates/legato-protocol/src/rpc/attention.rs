use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AttentionDecisionAction, AttentionItem, AttentionLane, AttentionMessage, AttentionStatus,
    ExitPlanAction,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionListResult {
    pub items: Vec<AttentionItem>,
    pub actionable_count: usize,
    pub unread_activity_count: usize,
    pub latest_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionGetParams {
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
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
    #[serde(default)]
    pub command_override: Option<String>,
    #[serde(default)]
    pub exit_plan_action: Option<ExitPlanAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionResolveResult {
    pub item: AttentionItem,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub idempotent_replay: bool,
    #[serde(default)]
    pub auto_resolved_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionAskParams {
    pub item_id: String,
    pub expected_version: i64,
    pub client_request_id: String,
    pub question: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionAskResult {
    pub item: AttentionItem,
    pub message: Option<AttentionMessage>,
    #[serde(default)]
    pub conflict: bool,
    #[serde(default)]
    pub idempotent_replay: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionMarkReadParams {
    pub item_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionMarkReadResult {
    pub updated_count: usize,
    pub unread_activity_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionRetrySummaryParams {
    pub item_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionMarkSeenParams {
    pub item_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionMarkSeenResult {
    pub updated_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionRewriteCommandParams {
    pub item_id: String,
    pub original_command: String,
    pub instruction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionRewriteCommandResult {
    pub rewritten_command: String,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct AttentionNotifyParams {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub blocking: bool,
}
