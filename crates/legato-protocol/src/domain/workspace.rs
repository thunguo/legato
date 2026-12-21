use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

/// Progressive UI & workspace mode: Calm Studio vs Engineering ADE.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    Calm,
    Engineering,
}

/// Isolation policy when running an agent against a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum IsolationMode {
    #[default]
    DirectSnapshot,
    WorktreeCow,
    ReadOnly,
}

/// Permission confirmation policy for interactive tool calls during a Run.
///
/// - `Ask` (default for writable runs): mutating tools & commands route to the global Attention Bus
///   so the user approves or denies from the Inbox without switching sessions.
/// - `Smart`: ConfirmRisky mode — auto-allows low-risk workspace operations while routing
///   destructive commands, sensitive paths, scripts flagged by RiskAnalyzer, and plan exits to human approval.
/// - `Auto`: allow workspace edits/commands automatically, while STILL enforcing hard command blacklists,
///   sensitive-path redlines, and plan-exit gates.
/// - `ReadOnly`: disallow mutating tools (enforced automatically when `IsolationMode::ReadOnly`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Ask,
    Smart,
    Auto,
    ReadOnly,
}

impl PermissionMode {
    /// Strict privilege rank (`ReadOnly < Ask < Smart < Auto`) for monotonic permission attenuation.
    #[must_use]
    pub const fn privilege_rank(self) -> u8 {
        match self {
            Self::ReadOnly => 0,
            Self::Ask => 1,
            Self::Smart => 2,
            Self::Auto => 3,
        }
    }

    /// Monotonic attenuation: child/sub-run permissions may NEVER exceed the parent ceiling.
    #[must_use]
    pub const fn attenuate(self, requested: Self) -> Self {
        if requested.privilege_rank() <= self.privilege_rank() {
            requested
        } else {
            self
        }
    }
}

/// Core Concept 1: Workspace / Project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub mode: WorkspaceMode,
    pub default_isolation: IsolationMode,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub path: String,
    pub git_remote: Option<String>,
    pub default_branch: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Summary of an atomic workspace rollback checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct SnapshotSummary {
    pub id: String,
    pub thread_id: String,
    pub run_id: Option<String>,
    pub kind: String,
    pub git_head: Option<String>,
    pub file_count: usize,
    pub created_at: i64,
}

/// One OSC-133 structured terminal command block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalBlock {
    pub id: String,
    pub workspace_id: String,
    pub command: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub running: bool,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// Real-time streaming terminal chunk pushed from `legatod`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalOutputEvent {
    pub block_id: String,
    pub workspace_id: String,
    pub chunk: String,
    pub done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitFileEntry {
    pub path: String,
    pub staged: bool,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitWorktreeEntry {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitStatusSummary {
    pub is_repo: bool,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub files: Vec<GitFileEntry>,
    pub worktrees: Vec<GitWorktreeEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ForgeKind {
    Issue,
    Pr,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ForgeContextItem {
    pub provider: String,
    pub kind: ForgeKind,
    pub number: String,
    pub title: String,
    pub body_md: String,
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ExternalEditor {
    Cursor,
    Vscode,
    Zed,
    Finder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DaemonStatus {
    pub daemon_version: String,
    pub protocol_version: u32,
    pub pid: u32,
    pub socket_path: String,
    pub ws_url: Option<String>,
    pub db_path: String,
    pub uptime_secs: u64,
    pub active_runs: usize,
    pub pending_approvals: usize,
    #[serde(default)]
    pub unread_activity: usize,
    #[serde(default)]
    pub latest_event_seq: u64,
    pub ready_agents: usize,
}
