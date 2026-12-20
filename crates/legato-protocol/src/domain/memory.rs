use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

/// Legacy RuleScope kept temporarily for wire compatibility with `rule.*` RPCs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RuleScope {
    Global,
    Project,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum RuleCategory {
    Instruction,
    Preference,
    Decision,
    Fact,
}

/// Redesign §3 & §4.1: strictly two user-facing scopes — Personal (follows you) and Workspace (follows this repo).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Personal,
    Workspace,
}

/// Redesign §3 & §4.1: strictly two kinds — Rule (always injected) and Memory (recalled on demand).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Rule,
    Memory,
}

/// Redesign D1: Workspace rules can live locally in ~/.legato-v2 or in the repo's managed AGENTS.md block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryStorage {
    #[default]
    Local,
    SharedAgentsMd,
}

/// Redesign §4.1: Suggested items come from agent proposals (`legato_remember`) and NEVER take effect until accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryState {
    #[default]
    Active,
    Suggested,
    Archived,
}

/// Semantic category of a `MemoryItem` (supports general facts, rules, and Legato orchestration habits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    #[default]
    General,
    Rule,
    OrchestrationPref,
}

/// Lifecycle freshness state updated by async Dreaming (D14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFreshnessState {
    #[default]
    Fresh,
    StaleSuspect,
    DecayedArchived,
}

/// How an item entered the memory store (D14 risk-tiered commit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAutoMode {
    #[default]
    Manual,
    AutoActive,
    PendingConfirm,
}

/// Coexistence policy with Claude Code's native project `MEMORY.md` (D14-②).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeNativeMemoryMode {
    #[default]
    CoexistDedup,
    StrictDisable,
}

/// Global settings for background `SmallModel` memory extraction, Dreaming, and native coexistence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryAutoSettings {
    pub auto_extract_enabled: bool,
    pub strict_confirm_all: bool,
    pub claude_native_mode: ClaudeNativeMemoryMode,
    pub dreaming_enabled: bool,
}

impl Default for MemoryAutoSettings {
    fn default() -> Self {
        Self {
            auto_extract_enabled: true,
            strict_confirm_all: false,
            claude_native_mode: ClaudeNativeMemoryMode::CoexistDedup,
            dreaming_enabled: true,
        }
    }
}

/// Summary report emitted after an async incremental Dreaming pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, TsExport)]
pub struct DreamingReport {
    pub merged_count: u32,
    pub stale_flagged_count: u32,
    pub decayed_archived_count: u32,
    pub pending_confirm_count: u32,
    pub ran_at: i64,
}

/// Provenance of a `MemoryItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MemorySource {
    Manual,
    AgentSuggested {
        agent_id: String,
        run_id: String,
        thread_id: String,
    },
    AutoExtracted {
        run_id: String,
        thread_id: String,
        shape: String,
    },
    Imported {
        path: String,
    },
    Correction {
        thread_id: String,
    },
}

/// Redesigned unified Rules & Memory entity (§4.1 & §7).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TsExport)]
pub struct MemoryItem {
    pub id: String,
    pub scope: MemoryScope,
    pub workspace_id: Option<String>,
    pub kind: MemoryKind,
    pub storage: MemoryStorage,
    pub state: MemoryState,
    pub content_md: String,
    pub source: MemorySource,
    #[serde(default)]
    pub category: MemoryCategory,
    #[serde(default)]
    pub path_globs: Vec<String>,
    #[serde(default)]
    pub anchor_files: Vec<String>,
    #[serde(default)]
    pub freshness_state: MemoryFreshnessState,
    #[serde(default)]
    pub auto_mode: MemoryAutoMode,
    #[serde(default)]
    pub confidence: Option<f64>,
    #[serde(default)]
    pub supersedes_memory_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub last_used_at: Option<i64>,
    pub use_count: u32,
    pub rev: u32,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Revision snapshot for real Undo & version history (§4.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryRevision {
    pub seq: i64,
    pub memory_id: String,
    pub rev: u32,
    pub content_md: String,
    pub state: MemoryState,
    pub changed_by: String,
    pub created_at: i64,
}

/// Candidate discovered during first-run read-only scan of AGENTS.md / CLAUDE.md / .cursor/rules / CLI files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryImportCandidate {
    pub id: String,
    pub scope: MemoryScope,
    pub kind: MemoryKind,
    pub content_md: String,
    pub source_path: String,
    pub source_label: String,
    pub already_imported: bool,
}

/// Push payload when rules/memories change or sync externally from AGENTS.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct MemoryUpdatedEvent {
    pub workspace_id: Option<String>,
    pub memory_id: Option<String>,
    pub global_rev: i64,
}

/// Core Concept 6: Rules & Memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct RuleMemory {
    pub id: String,
    pub scope: RuleScope,
    pub scope_id: Option<String>,
    pub category: RuleCategory,
    pub title: String,
    pub content_md: String,
    pub pinned: bool,
    pub source_run_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
