use std::collections::{HashMap, HashSet};

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{IsolationMode, NodeKind};
use crate::error::{ErrorCode, RpcError};

/// Declarative workflow definition serialized as YAML (bidirectional Canvas <-> YAML).
///
/// Only three node kinds exist: `agent`, `command`, and `gate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub isolation: IsolationMode,
    pub nodes: Vec<WorkflowNode>,
}

/// Bounded self-healing retry loop when a command/verification node fails (§5.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRetryPolicy {
    pub target_node_key: String,
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    #[serde(default)]
    pub inject: Vec<String>,
}

fn default_max_retries() -> u32 {
    2
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowNode {
    pub id: String,
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional)]
    pub deps: Vec<String>,
    /// Used when `kind == NodeKind::Agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Used when `kind == NodeKind::Command`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Used when `kind == NodeKind::Gate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_prompt: Option<String>,
    /// Used when `kind == NodeKind::Discuss | NodeKind::Compare`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional)]
    pub participants: Vec<String>,
    /// Optional bounded retry loop back to an upstream implementation node on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_fail: Option<WorkflowRetryPolicy>,
}

/// Result of validating a DAG workflow definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowValidation {
    pub valid: bool,
    pub topological_order: Vec<String>,
    pub issues: Vec<WorkflowIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowIssue {
    pub code: ErrorCode,
    pub node_id: Option<String>,
    pub detail: String,
}

impl WorkflowDef {
    /// Parse a workflow definition from YAML 1.2 text.
    pub fn from_yaml(source: &str) -> Result<Self, RpcError> {
        serde_saphyr::from_str::<Self>(source)
            .map_err(|err| RpcError::new(ErrorCode::WorkflowInvalid, err.to_string()))
    }

    /// Serialize this workflow definition into clean YAML text.
    pub fn to_yaml(&self) -> Result<String, RpcError> {
        serde_saphyr::to_string(self)
            .map_err(|err| RpcError::new(ErrorCode::WorkflowInvalid, err.to_string()))
    }

    /// Validate nodes, references, required kind-specific fields, and DAG acyclicity.
    ///
    /// Returns a deterministic topological ordering (Kahn's algorithm) when valid.
    #[must_use]
    pub fn validate(&self) -> WorkflowValidation {
        let mut issues = Vec::new();

        if self.name.trim().is_empty() {
            issues.push(WorkflowIssue {
                code: ErrorCode::WorkflowInvalid,
                node_id: None,
                detail: "workflow name must not be empty".to_owned(),
            });
        }

        if self.nodes.is_empty() {
            issues.push(WorkflowIssue {
                code: ErrorCode::WorkflowInvalid,
                node_id: None,
                detail: "workflow must declare at least one node".to_owned(),
            });
        }

        let mut seen = HashSet::new();
        for node in &self.nodes {
            if node.id.trim().is_empty() {
                issues.push(WorkflowIssue {
                    code: ErrorCode::WorkflowInvalid,
                    node_id: None,
                    detail: "node id must not be empty".to_owned(),
                });
                continue;
            }
            if !seen.insert(node.id.as_str()) {
                issues.push(WorkflowIssue {
                    code: ErrorCode::WorkflowInvalid,
                    node_id: Some(node.id.clone()),
                    detail: format!("duplicate node id '{}'", node.id),
                });
            }

            match node.kind {
                NodeKind::Agent => {
                    if node.prompt.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue {
                            code: ErrorCode::WorkflowInvalid,
                            node_id: Some(node.id.clone()),
                            detail: "agent node requires a non-empty prompt".to_owned(),
                        });
                    }
                }
                NodeKind::Command => {
                    if node.command.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue {
                            code: ErrorCode::WorkflowInvalid,
                            node_id: Some(node.id.clone()),
                            detail: "command node requires a non-empty command".to_owned(),
                        });
                    }
                }
                NodeKind::Gate => {}
                NodeKind::Discuss | NodeKind::Compare => {
                    if node.prompt.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue {
                            code: ErrorCode::WorkflowInvalid,
                            node_id: Some(node.id.clone()),
                            detail: "discuss/compare node requires a non-empty prompt".to_owned(),
                        });
                    }
                }
            }
        }

        // Validate optional `on_fail` bounded retry target exists and is not self.
        for node in &self.nodes {
            if let Some(retry) = &node.on_fail {
                if retry.target_node_key == node.id {
                    issues.push(WorkflowIssue {
                        code: ErrorCode::WorkflowInvalid,
                        node_id: Some(node.id.clone()),
                        detail: format!("node '{}' on_fail cannot target itself", node.id),
                    });
                } else if !seen.contains(retry.target_node_key.as_str()) {
                    issues.push(WorkflowIssue {
                        code: ErrorCode::WorkflowInvalid,
                        node_id: Some(node.id.clone()),
                        detail: format!(
                            "node '{}' on_fail targets unknown node '{}'",
                            node.id, retry.target_node_key
                        ),
                    });
                }
            }
        }

        let mut indegree: HashMap<&str, usize> = HashMap::new();
        let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
        for node in &self.nodes {
            indegree.entry(node.id.as_str()).or_insert(0);
            dependents.entry(node.id.as_str()).or_default();
        }

        for node in &self.nodes {
            for dep in &node.deps {
                if dep == &node.id {
                    issues.push(WorkflowIssue {
                        code: ErrorCode::WorkflowCycleDetected,
                        node_id: Some(node.id.clone()),
                        detail: format!("node '{}' cannot depend on itself", node.id),
                    });
                    continue;
                }
                if !seen.contains(dep.as_str()) {
                    issues.push(WorkflowIssue {
                        code: ErrorCode::WorkflowInvalid,
                        node_id: Some(node.id.clone()),
                        detail: format!("node '{}' depends on unknown node '{}'", node.id, dep),
                    });
                    continue;
                }
                if let Some(count) = indegree.get_mut(node.id.as_str()) {
                    *count += 1;
                }
                if let Some(list) = dependents.get_mut(dep.as_str()) {
                    list.push(node.id.as_str());
                }
            }
        }

        // Kahn's topological sort preserving declaration order for ties.
        let mut ready: Vec<&str> = self
            .nodes
            .iter()
            .filter(|n| indegree.get(n.id.as_str()).copied().unwrap_or(0) == 0)
            .map(|n| n.id.as_str())
            .collect();
        let mut order: Vec<String> = Vec::with_capacity(self.nodes.len());

        while let Some(current) = ready.first().copied() {
            ready.remove(0);
            order.push(current.to_owned());
            if let Some(children) = dependents.get(current) {
                for &child in children {
                    if let Some(deg) = indegree.get_mut(child) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.push(child);
                        }
                    }
                }
            }
        }

        if order.len() < seen.len() {
            issues.push(WorkflowIssue {
                code: ErrorCode::WorkflowCycleDetected,
                node_id: None,
                detail: "workflow dependency graph contains a cycle".to_owned(),
            });
            order.clear();
        }

        WorkflowValidation {
            valid: issues.is_empty(),
            topological_order: order,
            issues,
        }
    }
}
