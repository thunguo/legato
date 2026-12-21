use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{AgentSelection, DiffFile, ForgeKind, Patch, ReviewComment, TerminalBlock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalRunParams {
    pub workspace_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalListParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalListResult {
    pub blocks: Vec<TerminalBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct TerminalTroubleshootParams {
    pub block_id: String,
    pub thread_id: String,
    pub agent: AgentSelection,
    #[serde(default)]
    pub extra_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitStatusParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitDiffParams {
    pub workspace_id: String,
    pub path: String,
    #[serde(default)]
    pub staged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitDiffResult {
    pub path: String,
    pub staged: bool,
    pub patch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitStageParams {
    pub workspace_id: String,
    pub paths: Vec<String>,
    pub stage: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitGenerateCommitParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitGenerateCommitResult {
    pub message: String,
    pub staged_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitCommitParams {
    pub workspace_id: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitCommitResult {
    pub commit_sha: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitPushParams {
    pub workspace_id: String,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitPushResult {
    pub pushed: bool,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct GitFetchForgeParams {
    pub workspace_id: String,
    pub kind: ForgeKind,
    pub number: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchGetDiffParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchGetDiffResult {
    pub patch: Patch,
    pub diff_text: String,
    pub files: Vec<DiffFile>,
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchApplyHunksParams {
    pub patch_id: String,
    pub hunk_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchVerifyParams {
    pub patch_id: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchApplyParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchRevertParams {
    pub patch_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchCommentParams {
    pub patch_id: String,
    pub file_path: String,
    pub line_number: u32,
    pub body: String,
    #[serde(default)]
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchDispatchFixParams {
    pub patch_id: String,
    #[serde(default)]
    pub comment_id: Option<String>,
    pub instruction: String,
    pub agent: AgentSelection,
}
