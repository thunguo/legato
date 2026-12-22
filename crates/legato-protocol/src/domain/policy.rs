use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

/// Deterministic evaluation outcome for a declarative hard guardrail rule.
/// Strict precedence lattice: `Deny > Ask > Allow`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Default,
    Serialize,
    Deserialize,
    TsExport,
)]
#[serde(rename_all = "snake_case")]
pub enum PolicyEffect {
    Allow = 0,
    #[default]
    Ask = 1,
    Deny = 2,
}

impl PolicyEffect {
    /// Strict lattice join enforcing `Deny > Ask > Allow`.
    #[must_use]
    pub const fn max_precedence(self, other: Self) -> Self {
        match (self, other) {
            (Self::Deny, _) | (_, Self::Deny) => Self::Deny,
            (Self::Ask, _) | (_, Self::Ask) => Self::Ask,
            (Self::Allow, Self::Allow) => Self::Allow,
        }
    }
}

/// Scope at which a `PolicyRule` applies.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PolicyScope {
    #[default]
    Global,
    Workspace {
        workspace_id: String,
    },
    Session {
        thread_id: String,
    },
    Run {
        run_id: String,
    },
}

impl PolicyScope {
    #[must_use]
    pub fn as_db_parts(&self) -> (&'static str, &str) {
        match self {
            Self::Global => ("global", ""),
            Self::Workspace { workspace_id } => ("workspace", workspace_id.as_str()),
            Self::Session { thread_id } => ("session", thread_id.as_str()),
            Self::Run { run_id } => ("run", run_id.as_str()),
        }
    }

    #[must_use]
    pub fn from_db_parts(kind: &str, scope_id: &str) -> Self {
        match kind {
            "workspace" => Self::Workspace {
                workspace_id: scope_id.to_owned(),
            },
            "session" => Self::Session {
                thread_id: scope_id.to_owned(),
            },
            "run" => Self::Run {
                run_id: scope_id.to_owned(),
            },
            _ => Self::Global,
        }
    }
}

/// Provenance of a guardrail rule (hardlines cannot be bypassed by user/session Allow rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum PolicyOrigin {
    BuiltinHardline,
    #[default]
    UserConfigured,
    SessionAllowSimilar,
}

/// Argument-level match operator for lightweight MCP tool parameter guardrails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum ArgConditionOp {
    #[default]
    Equals,
    StartsWith,
    Contains,
    NotContains,
    Regex,
    HostIn,
}

/// Lightweight structured condition checked against a JSON argument field (e.g. `url`, `/path`, `repo.owner`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct ArgCondition {
    pub json_path: String,
    pub op: ArgConditionOp,
    pub value: String,
}

/// Unified guardrail target covering MCP tool invocations, workspace patch paths, and command execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PolicyTarget {
    McpTool {
        /// MCP server id, slug, or `"*"` for all servers.
        server_id: String,
        /// Tool name glob (e.g. `"*"`, `"create_*"`, `"delete_issue"`).
        tool_pattern: String,
        #[serde(default)]
        arg_conditions: Vec<ArgCondition>,
    },
    PatchPath {
        /// Workspace-relative glob (e.g. `"migrations/**"`, `".github/workflows/*"`).
        path_glob: String,
    },
    CommandExec {
        /// Command substring/glob pattern (e.g. `"git push*"`, `"rm -rf*"`, `"npm publish*"`).
        command_pattern: String,
        #[serde(default)]
        cwd_glob: Option<String>,
        /// Required for session grants. Never infer the issuer from display text.
        #[serde(default)]
        harness_id: Option<String>,
    },
}

/// Persisted declarative guardrail rule stored in SQLite `policy_rules` (physically isolated from soft `memory_items`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyRule {
    pub id: String,
    pub name: String,
    pub effect: PolicyEffect,
    pub scope: PolicyScope,
    pub origin: PolicyOrigin,
    pub target: PolicyTarget,
    #[serde(default = "default_policy_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub reason: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

const fn default_policy_enabled() -> bool {
    true
}

/// Authoritative decision returned by `L0 PolicyEvaluator`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyDecision {
    pub effect: PolicyEffect,
    #[serde(default)]
    pub matched_rule_id: Option<String>,
    #[serde(default)]
    pub matched_rule_name: Option<String>,
    #[serde(default)]
    pub origin: Option<PolicyOrigin>,
    pub reason: String,
}
