use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    AgentSelection, AttentionItem, EntityReference, ExecutionSlot, FilePatchPick, FuseStrategy,
    IsolationMode, Message, MessageSearchHit, NodeStatus, Patch, PermissionMode, Run, RunNode,
    RunShape, RunStatus, Thread, WorkflowRecord, WorkflowTemplate, WorkspaceMode,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RunStartParams {
    pub thread_id: String,
    pub prompt: String,
    /// Original composer text before attachments, references or execution context.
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
    #[serde(default)]
    pub workflow_yaml: Option<String>,
    #[serde(default)]
    pub workflow_def_id: Option<String>,
    #[serde(default)]
    pub references: Vec<EntityReference>,
    #[serde(default)]
    pub excluded_memory_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct RunStartResult {
    pub run: Run,
    pub nodes: Vec<RunNode>,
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
    pub file_picks: Vec<FilePatchPick>,
    #[serde(default)]
    pub synthesizer: Option<AgentSelection>,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub apply_immediately: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct RunFuseResult {
    pub strategy: FuseStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunStartResult>,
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
