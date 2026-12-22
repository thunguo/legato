use std::collections::{HashMap, HashSet, VecDeque};

use legato_ts_derive::TsExport;
use serde::{Deserialize, Serialize};

use crate::domain::{IsolationMode, NodeKind};
use crate::error::{ErrorCode, RpcError};

/// Join semantics controlling when a downstream DAG node activates across conditional branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowJoinPolicy {
    #[default]
    AllSuccess,
    NoneFailedMinOneSuccess,
    AnySuccess,
}

/// Conditional edge evaluated against an upstream node's structured artifact (`route_key` or JSON Pointer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowRouteCondition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_pointer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<String>,
    pub target_node_id: String,
}

/// Declarative workflow definition serialized as YAML (bidirectional Canvas <-> YAML).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub isolation: IsolationMode,
    /// When true, each DAG step runs in a clean native session fed strictly by prior `NodeArtifact`s.
    #[serde(default)]
    pub clean_session_per_step: bool,
    /// When true, read-only research/plan steps run without creating a worktree until the first write step.
    #[serde(default)]
    pub defer_worktree_until_write: bool,
    /// Deterministic fingerprint frozen at run launch to detect definition drift across resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_fingerprint: Option<String>,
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
    /// Join semantics when multiple upstream dependencies exist.
    #[serde(default)]
    pub join_policy: WorkflowJoinPolicy,
    /// Optional conditional downstream routes evaluated against this node's `NodeArtifact`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional)]
    pub routes: Vec<WorkflowRouteCondition>,
    /// Maximum gate-initiated upstream reworks allowed for this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_reworks: Option<u32>,
    /// Explicitly marks a research/planning node as read-only (enables deferred worktree creation).
    #[serde(default)]
    pub read_only: bool,
}

/// Result of validating a DAG workflow definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowValidation {
    pub valid: bool,
    pub topological_order: Vec<String>,
    pub issues: Vec<WorkflowIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TsExport)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowIssueSeverity {
    #[default]
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkflowSuggestedFix {
    InsertGateBefore { node_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TsExport)]
pub struct WorkflowIssue {
    pub code: ErrorCode,
    #[serde(default)]
    pub severity: WorkflowIssueSeverity,
    pub node_id: Option<String>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_fix: Option<WorkflowSuggestedFix>,
}

impl WorkflowIssue {
    #[must_use]
    pub fn error(code: ErrorCode, node_id: Option<String>, detail: impl Into<String>) -> Self {
        Self {
            code,
            severity: WorkflowIssueSeverity::Error,
            node_id,
            detail: detail.into(),
            suggested_fix: None,
        }
    }

    #[must_use]
    pub fn warning(
        code: ErrorCode,
        node_id: Option<String>,
        detail: impl Into<String>,
        suggested_fix: Option<WorkflowSuggestedFix>,
    ) -> Self {
        Self {
            code,
            severity: WorkflowIssueSeverity::Warning,
            node_id,
            detail: detail.into(),
            suggested_fix,
        }
    }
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

    /// Compute a deterministic 64-bit FNV-1a hex fingerprint of this workflow's executable structure.
    #[must_use]
    pub fn compute_fingerprint(&self) -> String {
        let mut copy = self.clone();
        copy.frozen_fingerprint = None;
        let canonical = serde_json::to_string(&copy).unwrap_or_default();
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in canonical.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    /// Built-in RPI (Research -> Plan -> Human Gate -> Implement -> Verify) template
    /// with deferred worktree creation and clean sessions per phase.
    #[must_use]
    pub fn rpi_template(task: &str) -> Self {
        let clean_task = if task.trim().is_empty() {
            "Implement the requested feature with minimal, well-tested vertical slices."
        } else {
            task.trim()
        };
        let mut def = Self {
            name: "RPI: Research -> Plan -> Implement".to_owned(),
            description:
                "Read-only research & concise vertical-slice plan with human gate before worktree implementation and verification."
                    .to_owned(),
            isolation: IsolationMode::WorktreeCow,
            clean_session_per_step: true,
            defer_worktree_until_write: true,
            frozen_fingerprint: None,
            nodes: vec![
                WorkflowNode {
                    id: "research".to_owned(),
                    kind: NodeKind::Agent,
                    label: Some("Research Codebase".to_owned()),
                    deps: Vec::new(),
                    agent: None,
                    model: None,
                    prompt: Some(format!(
                        "Read-only codebase research for task:\n{clean_task}\n\nList exact file paths, existing invariants, edge cases, and test entrypoints. Do NOT modify files."
                    )),
                    command: None,
                    gate_prompt: None,
                    participants: Vec::new(),
                    on_fail: None,
                    join_policy: WorkflowJoinPolicy::AllSuccess,
                    routes: Vec::new(),
                    max_reworks: Some(2),
                    read_only: true,
                },
                WorkflowNode {
                    id: "plan".to_owned(),
                    kind: NodeKind::Agent,
                    label: Some("Write Structure Plan".to_owned()),
                    deps: vec!["research".to_owned()],
                    agent: None,
                    model: None,
                    prompt: Some(format!(
                        "Draft a crisp <=50-line Markdown Structure Outline for:\n{clean_task}\n\nBreak into verifiable vertical slices with exact files, rollback risks, and test commands. Do NOT modify files."
                    )),
                    command: None,
                    gate_prompt: None,
                    participants: Vec::new(),
                    on_fail: None,
                    join_policy: WorkflowJoinPolicy::AllSuccess,
                    routes: Vec::new(),
                    max_reworks: Some(3),
                    read_only: true,
                },
                WorkflowNode {
                    id: "plan_gate".to_owned(),
                    kind: NodeKind::Gate,
                    label: Some("Review & Approve Plan".to_owned()),
                    deps: vec!["plan".to_owned()],
                    agent: None,
                    model: None,
                    prompt: None,
                    command: None,
                    gate_prompt: Some(
                        "Review the Markdown plan artifact (you can add inline comments or send back to 'plan' for rework before creating a worktree)."
                            .to_owned(),
                    ),
                    participants: Vec::new(),
                    on_fail: None,
                    join_policy: WorkflowJoinPolicy::AllSuccess,
                    routes: Vec::new(),
                    max_reworks: Some(3),
                    read_only: true,
                },
                WorkflowNode {
                    id: "implement".to_owned(),
                    kind: NodeKind::Agent,
                    label: Some("Implement Vertical Slices".to_owned()),
                    deps: vec!["plan_gate".to_owned()],
                    agent: None,
                    model: None,
                    prompt: Some(format!(
                        "Implement the approved plan cleanly in this isolated worktree for:\n{clean_task}\n\nFollow all inline review notes and write targeted tests."
                    )),
                    command: None,
                    gate_prompt: None,
                    participants: Vec::new(),
                    on_fail: None,
                    join_policy: WorkflowJoinPolicy::AllSuccess,
                    routes: Vec::new(),
                    max_reworks: Some(2),
                    read_only: false,
                },
                WorkflowNode {
                    id: "verify".to_owned(),
                    kind: NodeKind::Command,
                    label: Some("Run Verification".to_owned()),
                    deps: vec!["implement".to_owned()],
                    agent: None,
                    model: None,
                    prompt: None,
                    command: Some("git status --short".to_owned()),
                    gate_prompt: None,
                    participants: Vec::new(),
                    on_fail: Some(WorkflowRetryPolicy {
                        target_node_key: "implement".to_owned(),
                        max_retries: 2,
                        inject: vec!["Fix the verification error reported in the previous artifact.".to_owned()],
                    }),
                    join_policy: WorkflowJoinPolicy::AllSuccess,
                    routes: Vec::new(),
                    max_reworks: Some(2),
                    read_only: false,
                },
            ],
        };
        def.frozen_fingerprint = Some(def.compute_fingerprint());
        def
    }

    /// Validate nodes, references, required kind-specific fields, DAG acyclicity,
    /// `on_fail` ancestry & hidden mutual cycles, `routes` acyclicity, upstream artifact
    /// references, `read_only` command contradictions, and Gate-bypass high-risk paths.
    ///
    /// Returns a deterministic topological ordering (Kahn's algorithm) when there are no `Error`s.
    #[must_use]
    pub fn validate(&self) -> WorkflowValidation {
        let mut issues = Vec::new();

        if self.name.trim().is_empty() {
            issues.push(WorkflowIssue::error(
                ErrorCode::WorkflowInvalid,
                None,
                "workflow name must not be empty",
            ));
        }

        if self.nodes.is_empty() {
            issues.push(WorkflowIssue::error(
                ErrorCode::WorkflowInvalid,
                None,
                "workflow must declare at least one node",
            ));
        }

        let mut seen = HashSet::new();
        for node in &self.nodes {
            if node.id.trim().is_empty() {
                issues.push(WorkflowIssue::error(
                    ErrorCode::WorkflowInvalid,
                    None,
                    "node id must not be empty",
                ));
                continue;
            }
            if !seen.insert(node.id.as_str()) {
                issues.push(WorkflowIssue::error(
                    ErrorCode::WorkflowInvalid,
                    Some(node.id.clone()),
                    format!("duplicate node id '{}'", node.id),
                ));
            }

            match node.kind {
                NodeKind::Agent => {
                    if node.prompt.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue::error(
                            ErrorCode::WorkflowInvalid,
                            Some(node.id.clone()),
                            "agent node requires a non-empty prompt",
                        ));
                    }
                }
                NodeKind::Command => {
                    if node.command.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue::error(
                            ErrorCode::WorkflowInvalid,
                            Some(node.id.clone()),
                            "command node requires a non-empty command",
                        ));
                    }
                }
                NodeKind::Gate => {}
                NodeKind::Discuss | NodeKind::Compare => {
                    if node.prompt.as_deref().unwrap_or("").trim().is_empty() {
                        issues.push(WorkflowIssue::error(
                            ErrorCode::WorkflowInvalid,
                            Some(node.id.clone()),
                            "discuss/compare node requires a non-empty prompt",
                        ));
                    }
                }
            }
        }

        // Validate optional `on_fail` bounded retry target exists and is not self.
        for node in &self.nodes {
            if let Some(retry) = &node.on_fail {
                if retry.target_node_key == node.id {
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!("node '{}' on_fail cannot target itself", node.id),
                    ));
                } else if !seen.contains(retry.target_node_key.as_str()) {
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!(
                            "node '{}' on_fail targets unknown node '{}'",
                            node.id, retry.target_node_key
                        ),
                    ));
                }
            }
        }

        // Validate conditional `routes` targets exist and do not self-loop.
        for node in &self.nodes {
            for route in &node.routes {
                if route.target_node_id == node.id {
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowCycleDetected,
                        Some(node.id.clone()),
                        format!("node '{}' route cannot target itself", node.id),
                    ));
                } else if !seen.contains(route.target_node_id.as_str()) {
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!(
                            "node '{}' route targets unknown node '{}'",
                            node.id, route.target_node_id
                        ),
                    ));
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
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowCycleDetected,
                        Some(node.id.clone()),
                        format!("node '{}' cannot depend on itself", node.id),
                    ));
                    continue;
                }
                if !seen.contains(dep.as_str()) {
                    issues.push(WorkflowIssue::error(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!("node '{}' depends on unknown node '{}'", node.id, dep),
                    ));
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

        // Routes must be evaluated before their targets for graph analysis, even if
        // they are declared later. Parallel edges are counted and removed together.
        for node in &self.nodes {
            for route in &node.routes {
                let target = route.target_node_id.as_str();
                if target != node.id
                    && let Some(count) = indegree.get_mut(target)
                {
                    *count += 1;
                    dependents.entry(&node.id).or_default().push(target);
                }
            }
        }

        // Kahn's topological sort over both kinds of forward edge.
        let mut ready: VecDeque<&str> = self
            .nodes
            .iter()
            .filter(|n| indegree.get(n.id.as_str()).copied().unwrap_or(0) == 0)
            .map(|n| n.id.as_str())
            .collect();
        let mut order: Vec<String> = Vec::with_capacity(self.nodes.len());

        while let Some(current) = ready.pop_front() {
            order.push(current.to_owned());
            if let Some(children) = dependents.get(current) {
                for &child in children {
                    if let Some(deg) = indegree.get_mut(child) {
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.push_back(child);
                        }
                    }
                }
            }
        }

        if order.len() != seen.len() {
            issues.push(WorkflowIssue::error(
                ErrorCode::WorkflowCycleDetected,
                None,
                "workflow dependency graph (including conditional routes) contains a cycle",
            ));
        } else {
            // Only dependencies supply upstream artifacts and establish retry ancestry.
            // A route can deselect its target but cannot satisfy a dependency.
            let node_by_id: HashMap<&str, &WorkflowNode> =
                self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

            let mut ancestors: HashMap<&str, HashSet<&str>> = HashMap::new();
            for id in &order {
                let mut set = HashSet::new();
                if let Some(node) = node_by_id.get(id.as_str()) {
                    for dep in &node.deps {
                        set.insert(dep.as_str());
                        if let Some(dep_anc) = ancestors.get(dep.as_str()) {
                            set.extend(dep_anc.iter().copied());
                        }
                    }
                }
                ancestors.insert(id.as_str(), set);
            }

            // 1. Check `on_fail` ancestry and hidden mutual-retrigger loops.
            let mut retry_arcs: Vec<(&str, &str)> = Vec::new();
            for node in &self.nodes {
                if let Some(retry) = &node.on_fail
                    && retry.target_node_key != node.id
                    && seen.contains(retry.target_node_key.as_str())
                {
                    let is_ancestor = ancestors
                        .get(node.id.as_str())
                        .is_some_and(|a| a.contains(retry.target_node_key.as_str()));
                    if !is_ancestor {
                        issues.push(WorkflowIssue::error(
                            ErrorCode::WorkflowInvalid,
                            Some(node.id.clone()),
                            format!(
                                "node '{}' on_fail target '{}' must be an upstream ancestor",
                                node.id, retry.target_node_key
                            ),
                        ));
                    } else {
                        retry_arcs.push((node.id.as_str(), retry.target_node_key.as_str()));
                    }
                }
            }
            if let Some(cycle) = retry_cycle(&retry_arcs, &ancestors) {
                issues.push(WorkflowIssue::error(
                    ErrorCode::WorkflowCycleDetected,
                    Some(cycle[0].to_owned()),
                    format!(
                        "on_fail retries can retrigger mutually: {}",
                        cycle.join(" -> ")
                    ),
                ));
            }

            // 2. Upstream artifact reference contract checks (`{{steps.<id>...}}`, `{{node.<id>...}}`, `$artifact.<id>`).
            for node in &self.nodes {
                let mut texts: Vec<&str> = Vec::new();
                if let Some(p) = node.prompt.as_deref() {
                    texts.push(p);
                }
                if let Some(c) = node.command.as_deref() {
                    texts.push(c);
                }
                if let Some(retry) = &node.on_fail {
                    for inj in &retry.inject {
                        texts.push(inj.as_str());
                    }
                }
                let node_anc = ancestors.get(node.id.as_str());
                for text in texts {
                    for ref_id in extract_artifact_node_refs(text) {
                        if !seen.contains(ref_id.as_str()) {
                            issues.push(WorkflowIssue::error(
                                ErrorCode::WorkflowInvalid,
                                Some(node.id.clone()),
                                format!(
                                    "node '{}' references unknown upstream artifact node '{}'",
                                    node.id, ref_id
                                ),
                            ));
                        } else if !node_anc.is_some_and(|a| a.contains(ref_id.as_str())) {
                            issues.push(WorkflowIssue::warning(
                                ErrorCode::WorkflowInvalid,
                                Some(node.id.clone()),
                                format!(
                                    "node '{}' references artifact from '{}' which is not an upstream ancestor",
                                    node.id, ref_id
                                ),
                                None,
                            ));
                        }
                    }
                }
            }

            // 3. `read_only = true` command contradiction check.
            for node in &self.nodes {
                if node.read_only
                    && node.kind == NodeKind::Command
                    && let Some(cmd) = node.command.as_deref()
                    && command_looks_mutating_or_destructive(cmd)
                {
                    issues.push(WorkflowIssue::warning(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!(
                            "read_only command node '{}' runs a mutating/destructive command `{}`",
                            node.id,
                            cmd.trim()
                        ),
                        None,
                    ));
                }
            }

            // 4. Static Gate-bypass reachability for high-risk Command nodes, respecting
            //    `WorkflowJoinPolicy` (`AllSuccess`, `NoneFailedMinOneSuccess`, `AnySuccess`) and `routes`.
            let bypass_paths = self.find_gate_free_reachability(&order);
            for node in &self.nodes {
                if node.kind == NodeKind::Command
                    && let Some(cmd) = node.command.as_deref()
                    && command_is_static_high_risk(cmd)
                    && let Some(path) = bypass_paths.get(node.id.as_str())
                {
                    issues.push(WorkflowIssue::warning(
                        ErrorCode::WorkflowInvalid,
                        Some(node.id.clone()),
                        format!(
                            "high-risk command node '{}' (`{}`) is reachable without a Gate (bypass path: {})",
                            node.id,
                            cmd.trim(),
                            path.join(" -> ")
                        ),
                        Some(WorkflowSuggestedFix::InsertGateBefore {
                            node_id: node.id.clone(),
                        }),
                    ));
                }
            }
        }

        let has_error = issues
            .iter()
            .any(|i| i.severity == WorkflowIssueSeverity::Error);
        WorkflowValidation {
            valid: !has_error,
            topological_order: if has_error { Vec::new() } else { order },
            issues,
        }
    }

    /// Find a Gate-free witness for each reachable node in validation order.
    /// Routes can skip branches, but only `deps` participate in a join.
    #[must_use]
    pub fn find_gate_free_reachability(
        &self,
        topo_order: &[String],
    ) -> HashMap<String, Vec<String>> {
        let node_by_id: HashMap<&str, &WorkflowNode> =
            self.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        let mut reachable: HashMap<String, Vec<String>> = HashMap::new();
        let mut incoming_routes: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut skippable = HashSet::new();
        for id in topo_order {
            let Some(node) = node_by_id.get(id.as_str()) else {
                continue;
            };
            if node.kind == NodeKind::Gate {
                continue;
            }
            let mut path = if node.deps.is_empty() {
                // Even an incoming route from a Gate does not block an independent
                // entry. Show a routing path when one is available without a Gate.
                incoming_routes
                    .get(id.as_str())
                    .into_iter()
                    .flatten()
                    .filter_map(|source| reachable.get(*source))
                    .min_by_key(|path| path.len())
                    .cloned()
                    .unwrap_or_default()
            } else {
                let settled = node.deps.iter().all(|dep| {
                    reachable.contains_key(dep)
                        || match node.join_policy {
                            WorkflowJoinPolicy::AllSuccess => false,
                            WorkflowJoinPolicy::NoneFailedMinOneSuccess => {
                                skippable.contains(dep.as_str())
                            }
                            WorkflowJoinPolicy::AnySuccess => true,
                        }
                });
                if !settled {
                    continue;
                }
                // Every join needs at least one actual successful dependency.
                let Some(prefix) = node
                    .deps
                    .iter()
                    .filter_map(|dep| reachable.get(dep))
                    .min_by_key(|path| path.len())
                else {
                    continue;
                };
                prefix.clone()
            };
            path.push(id.clone());
            reachable.insert(id.clone(), path);

            // The scheduler keeps all targets when no route matches. A target
            // can be skipped only if another target can match in its place and
            // no unconditional edge to this target always selects it.
            let unconditional: HashSet<_> = node
                .routes
                .iter()
                .filter(|r| {
                    r.json_pointer.is_none() && r.route_key.as_deref().is_none_or(str::is_empty)
                })
                .map(|r| r.target_node_id.as_str())
                .collect();
            let has_alternative = node.routes.first().is_some_and(|first| {
                node.routes
                    .iter()
                    .any(|r| r.target_node_id != first.target_node_id)
            });
            for route in &node.routes {
                let target = route.target_node_id.as_str();
                incoming_routes
                    .entry(target)
                    .or_default()
                    .push(node.id.as_str());
                if has_alternative && !unconditional.contains(target) {
                    skippable.insert(target);
                }
            }
        }
        reachable
    }
}

/// A retry can re-trigger another check if its target feeds that check.
/// Exclude each bounded retry's own back edge, then look for cycles of any
/// length among checks. Walk iteratively to avoid recursion on user input.
fn retry_cycle<'a>(
    retries: &[(&'a str, &'a str)],
    ancestors: &HashMap<&str, HashSet<&str>>,
) -> Option<Vec<&'a str>> {
    let mut done = HashSet::new();
    let mut active = HashSet::new();
    for &(start, target) in retries {
        if done.contains(start) {
            continue;
        }
        let mut stack = vec![(start, target, retries.iter())];
        active.insert(start);
        while let Some((source, target, candidates)) = stack.last_mut() {
            let Some(&(next, next_target)) = candidates.next() else {
                done.insert(*source);
                active.remove(*source);
                stack.pop();
                continue;
            };
            if next == *source || done.contains(next) {
                continue;
            }
            if next != *target && !ancestors.get(next).is_some_and(|a| a.contains(*target)) {
                continue;
            }
            if !active.insert(next) {
                let mut cycle: Vec<_> = stack
                    .iter()
                    .map(|&(id, _, _)| id)
                    .skip_while(|&id| id != next)
                    .collect();
                cycle.push(next);
                return Some(cycle);
            }
            stack.push((next, next_target, retries.iter()));
        }
    }
    None
}

/// Extract explicit upstream node artifact references such as `{{steps.plan.output}}`,
/// `{{node.research}}`, or `$artifact.build`.
fn extract_artifact_node_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    for prefix in ["{{steps.", "{{node.", "$artifact."] {
        let mut cursor = text;
        while let Some(pos) = cursor.find(prefix) {
            let after = &cursor[pos + prefix.len()..];
            let id: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if !id.is_empty() && !refs.contains(&id) {
                refs.push(id);
            }
            cursor = after;
        }
    }
    refs
}

fn command_looks_mutating_or_destructive(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    const MUTATING_PATTERNS: &[&str] = &[
        "rm ",
        "mv ",
        "cp ",
        "sed -i",
        "chmod ",
        "chown ",
        "git push",
        "git reset",
        "git checkout --",
        "git clean",
        "npm publish",
        "cargo publish",
        "terraform apply",
        "kubectl apply",
        "kubectl delete",
        "drop table",
        "truncate table",
        " > ",
        " >> ",
    ];
    MUTATING_PATTERNS.iter().any(|pat| lower.contains(pat))
}

fn command_is_static_high_risk(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    const HIGH_RISK_PATTERNS: &[&str] = &[
        "rm -rf",
        "rm -fr",
        "git push",
        "git reset --hard",
        "git clean -fdx",
        "sudo ",
        "npm publish",
        "cargo publish",
        "terraform apply",
        "terraform destroy",
        "kubectl apply",
        "kubectl delete",
        "drop table",
        "truncate table",
        "deploy",
        "| sh",
        "| bash",
    ];
    HIGH_RISK_PATTERNS.iter().any(|pat| lower.contains(pat))
}
