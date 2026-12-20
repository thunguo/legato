use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{
    MemoryAutoMode, MemoryCategory, MemoryImportCandidate, MemoryItem, MemoryKind, MemoryRevision,
    MemoryScope, MemorySource, MemoryState, MemoryStorage, RuleCategory, RuleMemory, RuleScope,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct RuleListParams {
    #[serde(default)]
    pub scope: Option<RuleScope>,
    #[serde(default)]
    pub scope_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RuleListResult {
    pub rules: Vec<RuleMemory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RuleUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: RuleScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    pub category: RuleCategory,
    pub title: String,
    pub content_md: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct MemoryListParams {
    #[serde(default)]
    pub scope: Option<MemoryScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub state: Option<MemoryState>,
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryListResult {
    pub items: Vec<MemoryItem>,
    pub global_rev: i64,
    pub rules_tokens_est: usize,
    pub rules_over_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    pub content_md: String,
    #[serde(default)]
    pub source: Option<MemorySource>,
    #[serde(default)]
    pub category: Option<MemoryCategory>,
    #[serde(default)]
    pub path_globs: Option<Vec<String>>,
    #[serde(default)]
    pub anchor_files: Option<Vec<String>>,
    #[serde(default)]
    pub auto_mode: Option<MemoryAutoMode>,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub supersedes_memory_id: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
}

impl Default for MemoryUpsertParams {
    fn default() -> Self {
        Self {
            id: None,
            scope: MemoryScope::Personal,
            workspace_id: None,
            kind: MemoryKind::Memory,
            storage: None,
            content_md: String::new(),
            source: None,
            category: None,
            path_globs: None,
            anchor_files: None,
            auto_mode: None,
            confidence: None,
            supersedes_memory_id: None,
            tags: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryDeleteResult {
    pub deleted: bool,
    pub item: Option<MemoryItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryUndoParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryUndoResult {
    pub item: MemoryItem,
    pub restored_from_archive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryRevisionsParams {
    pub memory_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryRevisionsResult {
    pub revisions: Vec<MemoryRevision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryResolveSuggestionParams {
    pub id: String,
    pub accept: bool,
    #[serde(default)]
    pub scope: Option<MemoryScope>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub kind: Option<MemoryKind>,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    #[serde(default)]
    pub content_md: Option<String>,
    #[serde(default)]
    pub replace_memory_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct MemoryPreviewInjectionParams {
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub excluded_memory_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryPreviewInjectionResult {
    pub rules: Vec<MemoryItem>,
    pub memories: Vec<MemoryItem>,
    pub repo_docs: Vec<String>,
    pub rules_tokens_est: usize,
    pub memories_tokens_est: usize,
    pub rules_over_budget: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct MemoryImportScanParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryImportScanResult {
    pub candidates: Vec<MemoryImportCandidate>,
    pub unimported_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryImportApplyItem {
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    #[serde(default)]
    pub storage: Option<MemoryStorage>,
    pub content_md: String,
    pub source_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryImportApplyParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub items: Vec<MemoryImportApplyItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryImportApplyResult {
    pub imported: Vec<MemoryItem>,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct MemoryRunDreamingParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryExportToCliParams {
    pub agent_id: String,
    pub scope: MemoryScope,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryExportToCliResult {
    pub target_path: String,
    pub backup_path: Option<String>,
    pub exported_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RulePromoteFromRunParams {
    pub run_id: String,
    pub title: String,
    pub scope: RuleScope,
    #[serde(default)]
    pub scope_id: Option<String>,
    #[serde(default)]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RuleDeleteParams {
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RuleDeleteResult {
    pub deleted: bool,
}
