use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    DaemonStatus, ExternalEditor, IsolationMode, NativePermissionSelection, PermissionContextKind,
    Project, SnapshotSummary, Workspace, WorkspaceHarnessPermission, WorkspaceMode,
};
use crate::events::PushEvent;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DaemonHelloParams {
    pub client_name: String,
    pub client_version: String,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DaemonHelloResult {
    pub compatible: bool,
    pub daemon_version: String,
    pub protocol_version: u32,
    pub status: DaemonStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct ShutdownForUpgradeParams {
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub grace_period_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ShutdownForUpgradeResult {
    pub accepted: bool,
    pub drained_runs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceCreateParams {
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub mode: WorkspaceMode,
    #[serde(default)]
    pub default_isolation: IsolationMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceListResult {
    pub workspaces: Vec<Workspace>,
    pub projects: Vec<Project>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ProjectCreateParams {
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub git_remote: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct EventsReplayParams {
    pub since_seq: u64,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct SequencedPushEvent {
    pub seq: u64,
    pub event: PushEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct EventsReplayResult {
    pub events: Vec<SequencedPushEvent>,
    pub latest_seq: u64,
    pub oldest_seq: u64,
    pub needs_snapshot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceReadFileParams {
    pub workspace_id: String,
    pub rel_path: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceReadFileResult {
    pub rel_path: String,
    pub content: String,
    #[serde(default)]
    pub mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceWriteFileParams {
    pub workspace_id: String,
    pub rel_path: String,
    pub content: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub expected_mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceWriteFileResult {
    pub rel_path: String,
    pub bytes_written: usize,
    #[serde(default)]
    pub mtime_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceOpenExternalParams {
    pub workspace_id: String,
    pub editor: ExternalEditor,
    #[serde(default)]
    pub rel_path: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceOpenExternalResult {
    pub launched: bool,
    pub target_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceListFilesParams {
    pub workspace_id: String,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceListFilesResult {
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SnapshotListParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SnapshotListResult {
    pub snapshots: Vec<SnapshotSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SnapshotRestoreParams {
    pub snapshot_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SnapshotRestoreResult {
    pub snapshot_id: String,
    pub restored_files: usize,
    pub removed_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspacePackParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub root_path: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspacePackResult {
    pub root_path: String,
    pub files_included: usize,
    pub truncated: bool,
    pub packed_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceGetHarnessPermissionsParams {
    pub workspace_id: String,
    #[serde(default)]
    pub context_kind: Option<PermissionContextKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceGetHarnessPermissionsResult {
    pub permissions: Vec<WorkspaceHarnessPermission>,
}

const fn default_smart_risk_assist() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceSetHarnessPermissionParams {
    pub workspace_id: String,
    #[serde(default)]
    pub context_kind: PermissionContextKind,
    pub agent_id: String,
    pub selection: NativePermissionSelection,
    #[serde(default = "default_smart_risk_assist")]
    pub smart_risk_assist: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkspaceSetHarnessPermissionResult {
    pub permission: WorkspaceHarnessPermission,
}
