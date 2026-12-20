use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    #[default]
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum PatchApplyStatus {
    #[default]
    Draft,
    Applied,
    Reverted,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PatchFileSummary {
    pub path: String,
    pub additions: u32,
    pub deletions: u32,
    pub status: String,
}

/// Core Concept 4: Patch & Verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct Patch {
    pub id: String,
    pub run_id: String,
    pub node_id: Option<String>,
    pub thread_id: String,
    pub title: String,
    pub summary: String,
    pub base_ref: Option<String>,
    pub target_branch: Option<String>,
    pub worktree_path: Option<String>,
    pub diff_blob_hash: String,
    pub files_changed: Vec<PatchFileSummary>,
    pub verification_status: VerificationStatus,
    pub verification_log: Option<String>,
    pub apply_status: PatchApplyStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ReviewComment {
    pub id: String,
    pub patch_id: String,
    pub file_path: String,
    pub line_number: u32,
    pub author: String,
    pub body: String,
    pub resolved: bool,
    pub created_at: i64,
}

/// One parsed diff hunk within a unified patch for Hunk-level keep/revert review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiffHunk {
    pub hunk_id: String,
    pub file_path: String,
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub additions: u32,
    pub deletions: u32,
    pub lines: Vec<String>,
}

/// Structured per-file view of a unified diff for PR-grade Patch & Verify UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct DiffFile {
    pub path: String,
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub hunks: Vec<DiffHunk>,
}

/// File pick mapping for `FuseStrategy::MixByFile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct FilePatchPick {
    pub file_path: String,
    pub patch_id: String,
}
