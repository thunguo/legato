use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{PolicyEffect, PolicyOrigin, PolicyRule, PolicyScope, PolicyTarget};

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TsExport)]
pub struct PolicyListParams {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub origin: Option<PolicyOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyListResult {
    pub rules: Vec<PolicyRule>,
    #[serde(default)]
    pub strict_workflow_safety: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyUpsertParams {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub effect: PolicyEffect,
    pub scope: PolicyScope,
    #[serde(default)]
    pub origin: PolicyOrigin,
    pub target: PolicyTarget,
    #[serde(default = "default_rule_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

const fn default_rule_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyDeleteParams {
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyListSessionGrantsParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyRevokeParams {
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyWorkflowStrictParams {
    pub workspace_id: String,
    pub strict_workflow_safety: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct PolicyWorkflowStrictResult {
    pub workspace_id: String,
    pub strict_workflow_safety: bool,
}
