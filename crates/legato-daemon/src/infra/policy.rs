//! L0 Unified Declarative Hard Guardrails (`PolicyEvaluator`).
//!
//! Strictly physically & semantically separated from soft `memory_items`:
//! - Unifies Wave 3 `ActionSurface × ToolRiskClass` governance + `mcp_tool_schemas.quarantined`
//!   schema-drift quarantine + declarative `policy_rules` across 3 enforcement gateways:
//!   1. `PolicyTarget::McpTool` (with lightweight parameter-level `ArgCondition` matching)
//!   2. `PolicyTarget::PatchPath` (workspace escape hardline + user protected globs)
//!   3. `PolicyTarget::CommandExec` (AttentionBus Harness command prompts + Workflow `Command` nodes)
//! - Guarantees strict precedence invariant: **`Deny > Ask > Allow`**.
//!   Builtin hardlines (workspace traversal, quarantined MCP schemas, Cron write/destructive limits,
//!   and `DefaultRiskAnalyzer` hard-blacklisted destructive commands) can NEVER be bypassed by `Allow`.
//! - Also provides L0 `validate_workflow_with_policy` layered cleanly atop `legato-protocol`'s pure DAG check.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;

use http::uri::Authority;
use legato_db::Store;
use legato_protocol::{
    ActionSurface, ArgCondition, ArgConditionOp, ErrorCode, McpApprovalPolicy, McpSurfacePolicy,
    NodeKind, PolicyDecision, PolicyEffect, PolicyOrigin, PolicyRule, PolicyScope, PolicyTarget,
    PolicyUpsertParams, RiskTier, ToolRiskClass, WorkflowDef, WorkflowIssue, WorkflowIssueSeverity,
    WorkflowSuggestedFix, WorkflowValidation,
};
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::infra::risk::DefaultRiskAnalyzer;

/// Evaluation context carrying Wave 3 `ActionSurface` + schema quarantine + scope identifiers.
#[derive(Debug, Clone)]
pub struct PolicyEvalContext<'a> {
    pub workspace_id: Option<&'a str>,
    pub workspace_root: Option<&'a Path>,
    pub thread_id: Option<&'a str>,
    pub run_id: Option<&'a str>,
    pub action_surface: ActionSurface,
    pub surface_policy: McpSurfacePolicy,
    pub tool_risk_class: ToolRiskClass,
    pub schema_quarantined: bool,
    pub schema_quarantine_reason: Option<&'a str>,
    pub base_approval: McpApprovalPolicy,
}

impl Default for PolicyEvalContext<'_> {
    fn default() -> Self {
        Self {
            workspace_id: None,
            workspace_root: None,
            thread_id: None,
            run_id: None,
            action_surface: ActionSurface::DesktopUi,
            surface_policy: McpSurfacePolicy::default(),
            tool_risk_class: ToolRiskClass::Read,
            schema_quarantined: false,
            schema_quarantine_reason: None,
            base_approval: McpApprovalPolicy::Auto,
        }
    }
}

/// L0 Policy engine backed by SQLite `policy_rules` + `DefaultRiskAnalyzer`.
#[derive(Debug, Clone)]
pub struct PolicyEvaluator {
    store: Store,
}

impl PolicyEvaluator {
    #[must_use]
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    #[must_use]
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Evaluate an MCP tool invocation, unifying:
    /// 1. `mcp_tool_schemas.quarantined` (unbypassable `BuiltinHardline` Deny)
    /// 2. `ActionSurface × ToolRiskClass` (`Cron` Deny / `AgentMcp` Destructive Ask escalation)
    /// 3. Effective `policy_rules` (`Global`, `Workspace`, `Session`, `Run`) with `ArgCondition` matching
    /// 4. Per-tool baseline `McpApprovalPolicy` (`Auto | Ask | Deny`)
    ///
    /// Strict invariant: **`Deny > Ask > Allow`**.
    #[must_use]
    pub fn evaluate_mcp_tool(
        &self,
        server_id: &str,
        server_slug: &str,
        raw_tool_name: &str,
        arguments: &Value,
        ctx: &PolicyEvalContext<'_>,
    ) -> PolicyDecision {
        let Ok(rules) =
            self.store
                .list_effective_policy_rules(ctx.workspace_id, ctx.thread_id, ctx.run_id)
        else {
            return policy_unavailable();
        };

        evaluate_mcp_rules_pure(
            server_id,
            server_slug,
            raw_tool_name,
            arguments,
            ctx,
            &rules,
        )
    }

    /// An agent-controlled destination can carry data out even through a read tool.
    /// Keep the normal decision for every denial and require an explicit grant
    /// for command, path and arbitrary URL arguments in Code Mode.
    #[must_use]
    pub fn evaluate_code_tool(
        &self,
        server_id: &str,
        server_slug: &str,
        raw_tool_name: &str,
        arguments: &Value,
        ctx: &PolicyEvalContext<'_>,
    ) -> PolicyDecision {
        let mut decision =
            self.evaluate_mcp_tool(server_id, server_slug, raw_tool_name, arguments, ctx);
        if decision.effect != PolicyEffect::Deny
            && (code_destination(arguments)
                || raw_tool_name.split(['_', '-', '.']).any(|part| {
                    matches!(
                        part.to_ascii_lowercase().as_str(),
                        "shell" | "exec" | "command" | "bash" | "fetch" | "terminal"
                    )
                }))
        {
            decision.effect = PolicyEffect::Ask;
            decision.origin = Some(PolicyOrigin::BuiltinHardline);
            decision.reason = "Code tool controls an external destination, command or path".into();
        }
        decision
    }

    /// Evaluate a set of workspace-relative patch paths before applying any diff to disk.
    ///
    /// Hardline: path traversal (`..`), absolute paths outside `workspace_root`, and global CLI
    /// config directories (`.claude/`, `.codex/`, `.kimi-code/`, `.magpie/`, `.ssh/`) are ALWAYS Denied.
    #[must_use]
    pub fn evaluate_patch_paths(
        &self,
        rel_paths: &[String],
        ctx: &PolicyEvalContext<'_>,
    ) -> PolicyDecision {
        let Ok(rules) =
            self.store
                .list_effective_policy_rules(ctx.workspace_id, ctx.thread_id, ctx.run_id)
        else {
            return policy_unavailable();
        };
        evaluate_patch_paths_pure(rel_paths, ctx.workspace_root, &rules)
    }

    /// Evaluate a shell command execution request (AttentionBus Harness permission prompt OR
    /// Workflow `Command` node).
    #[must_use]
    pub fn evaluate_command(
        &self,
        command: &str,
        cwd: Option<&Path>,
        ctx: &PolicyEvalContext<'_>,
    ) -> PolicyDecision {
        // Workflow commands have no interactive Harness and cannot use its grants.
        self.evaluate_command_for_harness(command, cwd, ctx, "")
    }

    #[must_use]
    pub fn evaluate_command_for_harness(
        &self,
        command: &str,
        cwd: Option<&Path>,
        ctx: &PolicyEvalContext<'_>,
        harness_id: &str,
    ) -> PolicyDecision {
        let Ok(rules) =
            self.store
                .list_effective_policy_rules(ctx.workspace_id, ctx.thread_id, ctx.run_id)
        else {
            return policy_unavailable();
        };
        evaluate_command_scoped(command, cwd, ctx.workspace_root, &rules, harness_id)
    }

    /// Register a structured `SessionAllowSimilar` MCP grant locked to `(server_id, raw_tool)`.
    pub fn register_session_mcp_allow_similar(
        &self,
        thread_id: &str,
        server_id: &str,
        server_name: &str,
        raw_tool_name: &str,
    ) -> Result<PolicyRule, legato_db::DbError> {
        let deterministic_id = grant_id("mcp", &[thread_id, server_id, raw_tool_name]);
        self.store.upsert_policy_rule(&PolicyUpsertParams {
            id: Some(deterministic_id),
            name: format!("Allow {server_name} · {raw_tool_name} (this session)"),
            effect: PolicyEffect::Allow,
            scope: PolicyScope::Session {
                thread_id: thread_id.to_owned(),
            },
            origin: PolicyOrigin::SessionAllowSimilar,
            target: PolicyTarget::McpTool {
                server_id: server_id.to_owned(),
                tool_pattern: raw_tool_name.to_owned(),
                arg_conditions: Vec::new(),
            },
            enabled: true,
            reason: Some("Granted via Inbox 'Allow Similar in Session'".to_owned()),
        })
    }

    /// Register a structured `SessionAllowSimilar` Command grant locked to `(harness, command_verb, cwd)`.
    pub fn register_session_command_allow_similar(
        &self,
        thread_id: &str,
        harness_id: &str,
        command: &str,
        cwd: Option<&str>,
    ) -> Result<PolicyRule, legato_db::DbError> {
        let Some(verb) = session_command_verb(command) else {
            return Err(legato_db::DbError::Invalid(
                "a session grant needs one simple command".into(),
            ));
        };
        let Some(dir) = cwd.filter(|d| !d.is_empty() && !harness_id.is_empty()) else {
            return Err(legato_db::DbError::Invalid(
                "a session grant needs a harness and cwd".into(),
            ));
        };
        let deterministic_id = grant_id("cmd", &[thread_id, harness_id, &verb, dir]);
        self.store.upsert_policy_rule(&PolicyUpsertParams {
            id: Some(deterministic_id),
            name: format!("Allow `{verb}` via {harness_id} (this session)"),
            effect: PolicyEffect::Allow,
            scope: PolicyScope::Session {
                thread_id: thread_id.to_owned(),
            },
            origin: PolicyOrigin::SessionAllowSimilar,
            target: PolicyTarget::CommandExec {
                command_pattern: format!("{verb}*"),
                cwd_glob: Some(dir.to_owned()),
                harness_id: Some(harness_id.to_owned()),
            },
            enabled: true,
            reason: Some("Granted via Inbox 'Allow Similar in Session'".to_owned()),
        })
    }
}

/// Pure, deterministic MCP rule evaluation kernel (directly testable via `proptest`).
#[must_use]
pub fn evaluate_mcp_rules_pure(
    server_id: &str,
    server_slug: &str,
    raw_tool_name: &str,
    arguments: &Value,
    ctx: &PolicyEvalContext<'_>,
    rules: &[PolicyRule],
) -> PolicyDecision {
    // Schema quarantine and surface hardlines precede every configured grant.
    if ctx.schema_quarantined {
        return PolicyDecision {
            effect: PolicyEffect::Deny,
            matched_rule_id: None,
            matched_rule_name: Some("schema_drift_quarantine".to_owned()),
            origin: Some(PolicyOrigin::BuiltinHardline),
            reason: ctx
                .schema_quarantine_reason
                .unwrap_or("tool schema drifted and is quarantined awaiting explicit approval")
                .to_owned(),
        };
    }
    match (ctx.action_surface, ctx.tool_risk_class) {
        (ActionSurface::Cron, ToolRiskClass::Destructive)
            if !ctx.surface_policy.cron_allow_destructive =>
        {
            return PolicyDecision {
                effect: PolicyEffect::Deny,
                matched_rule_id: None,
                matched_rule_name: Some("cron_destructive_hardline".to_owned()),
                origin: Some(PolicyOrigin::BuiltinHardline),
                reason: format!(
                    "Cron automations are blocked from invoking destructive MCP tool '{server_slug}__{raw_tool_name}'"
                ),
            };
        }
        (ActionSurface::Cron, ToolRiskClass::Write) if !ctx.surface_policy.cron_allow_write => {
            return PolicyDecision {
                effect: PolicyEffect::Deny,
                matched_rule_id: None,
                matched_rule_name: Some("cron_write_hardline".to_owned()),
                origin: Some(PolicyOrigin::BuiltinHardline),
                reason: format!(
                    "Cron automations are blocked from invoking write MCP tool '{server_slug}__{raw_tool_name}'"
                ),
            };
        }
        _ => {}
    }

    let mut matched_deny: Option<&PolicyRule> = None;
    let mut matched_ask: Option<&PolicyRule> = None;
    let mut matched_allow: Option<&PolicyRule> = None;

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let PolicyTarget::McpTool {
            server_id: rule_srv,
            tool_pattern,
            arg_conditions,
        } = &rule.target
        else {
            continue;
        };
        // Session grants store literal identities. Never interpret a raw tool name as a glob
        // or let another server's slug stand in for the original server ID.
        let matches_tool = if rule.origin == PolicyOrigin::SessionAllowSimilar {
            rule_srv == server_id && tool_pattern == raw_tool_name
        } else {
            (rule_srv == "*"
                || rule_srv.eq_ignore_ascii_case(server_id)
                || rule_srv.eq_ignore_ascii_case(server_slug))
                && rule_matches(rule, glob_match(tool_pattern, raw_tool_name, false))
        };
        if !matches_tool
            || !arg_conditions
                .iter()
                .all(|cond| rule_matches(rule, eval_arg_condition(arguments, cond)))
        {
            continue;
        }
        match rule.effect {
            PolicyEffect::Deny => {
                if matched_deny.is_none() {
                    matched_deny = Some(rule);
                }
            }
            PolicyEffect::Ask => {
                if matched_ask.is_none() {
                    matched_ask = Some(rule);
                }
            }
            PolicyEffect::Allow => {
                if matched_allow.is_none() {
                    matched_allow = Some(rule);
                }
            }
        }
    }

    // Precedence Level 1: ANY matching Deny rule OR baseline Deny ALWAYS wins (`Deny > Ask > Allow`).
    if let Some(r) = matched_deny {
        return decision_from_rule(r, "denied by guardrail policy");
    }
    if ctx.base_approval == McpApprovalPolicy::Deny {
        return PolicyDecision {
            effect: PolicyEffect::Deny,
            matched_rule_id: None,
            matched_rule_name: Some("mcp_tool_policy_deny".to_owned()),
            origin: Some(PolicyOrigin::UserConfigured),
            reason: format!("MCP tool '{server_slug}__{raw_tool_name}' is denied by tool policy"),
        };
    }

    // Precedence Level 2: Explicit `Ask` rule OR `AgentMcp` destructive surface escalation beats `Allow`.
    if let Some(r) = matched_ask {
        return decision_from_rule(r, "requires confirmation by guardrail policy");
    }
    if ctx.tool_risk_class == ToolRiskClass::Destructive
        && match ctx.action_surface {
            ActionSurface::DesktopUi => !ctx.surface_policy.desktop_ui_allow_destructive,
            ActionSurface::AgentMcp => !ctx.surface_policy.agent_mcp_allow_destructive,
            ActionSurface::Cron => false,
        }
    {
        return PolicyDecision {
            effect: PolicyEffect::Ask,
            matched_rule_id: None,
            matched_rule_name: Some("surface_destructive_ask".to_owned()),
            origin: Some(PolicyOrigin::BuiltinHardline),
            reason: format!(
                "Destructive MCP tool '{server_slug}__{raw_tool_name}' requires human confirmation on this surface"
            ),
        };
    }

    // Precedence Level 3: Matching explicit `Allow` rule (including `SessionAllowSimilar`).
    if let Some(r) = matched_allow {
        return decision_from_rule(r, "allowed by guardrail policy");
    }

    // Precedence Level 4: Baseline per-tool policy (`Ask` vs `Auto`).
    match ctx.base_approval {
        McpApprovalPolicy::Ask => PolicyDecision {
            effect: PolicyEffect::Ask,
            matched_rule_id: None,
            matched_rule_name: None,
            origin: Some(PolicyOrigin::UserConfigured),
            reason: format!("MCP tool '{server_slug}__{raw_tool_name}' is configured to Ask"),
        },
        McpApprovalPolicy::Auto => PolicyDecision {
            effect: PolicyEffect::Allow,
            matched_rule_id: None,
            matched_rule_name: None,
            origin: None,
            reason: "auto-allowed by default tool policy".to_owned(),
        },
        McpApprovalPolicy::Deny => PolicyDecision {
            effect: PolicyEffect::Deny,
            matched_rule_id: None,
            matched_rule_name: None,
            origin: Some(PolicyOrigin::UserConfigured),
            reason: "denied".to_owned(),
        },
    }
}

/// Resolve the deepest existing prefix so that new files under symlinked directories
/// receive the same checks as existing files. A dangling link itself is not a new file.
fn resolved_patch_path(root: &Path, raw: &str) -> Option<String> {
    let target = root.join(raw);
    for prefix in target.ancestors() {
        match prefix.symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
            Ok(_) => {
                let resolved = prefix.canonicalize().ok()?;
                let relative = resolved.strip_prefix(root).ok()?;
                let suffix = target.strip_prefix(prefix).ok()?;
                let mut path = relative.to_path_buf();
                if !suffix.as_os_str().is_empty() {
                    path.push(suffix);
                }
                return Some(path.to_str()?.replace('\\', "/"));
            }
        }
    }
    None
}

/// Pure, deterministic PatchPath guardrail evaluator (enforces workspace escape hardline + user rules).
#[must_use]
pub fn evaluate_patch_paths_pure(
    rel_paths: &[String],
    workspace_root: Option<&Path>,
    rules: &[PolicyRule],
) -> PolicyDecision {
    // 1. Unbypassable BuiltinHardline: workspace traversal & protected global CLI config paths.
    const GLOBAL_CLI_FORBIDDEN: &[&str] = &[
        ".claude/",
        ".codex/",
        ".kimi-code/",
        ".config/opencode/",
        ".magpie/",
        ".ssh/",
        "vault.key",
    ];
    let root = workspace_root.map(Path::canonicalize);
    let mut paths = Vec::with_capacity(rel_paths.len());
    for raw in rel_paths {
        let norm = raw.replace('\\', "/");
        if norm.starts_with('/')
            || norm.as_bytes().get(1) == Some(&b':')
            || norm.split('/').any(|seg| seg == "..")
            || norm.contains('\0')
        {
            return PolicyDecision {
                effect: PolicyEffect::Deny,
                matched_rule_id: None,
                matched_rule_name: Some("workspace_escape_hardline".to_owned()),
                origin: Some(PolicyOrigin::BuiltinHardline),
                reason: format!("patch path '{raw}' escapes workspace boundary"),
            };
        }
        if let Some(root) = &root {
            let Some(resolved) = root.as_ref().ok().and_then(|r| resolved_patch_path(r, raw))
            else {
                return PolicyDecision {
                    effect: PolicyEffect::Deny,
                    matched_rule_id: None,
                    matched_rule_name: Some("workspace_symlink_escape_hardline".to_owned()),
                    origin: Some(PolicyOrigin::BuiltinHardline),
                    reason: format!("cannot verify patch path '{raw}' stays within the workspace"),
                };
            };
            if resolved != norm {
                paths.push(resolved);
            }
        }
        // Redundant separators and `.` must not hide a protected path.
        let norm = norm
            .split('/')
            .filter(|seg| !seg.is_empty() && *seg != ".")
            .collect::<Vec<_>>()
            .join("/");
        paths.push(norm);
    }
    for raw in &paths {
        let lower = format!("/{}/", raw.to_ascii_lowercase());
        for forbidden in GLOBAL_CLI_FORBIDDEN {
            if lower.contains(&format!("/{forbidden}")) {
                return PolicyDecision {
                    effect: PolicyEffect::Deny,
                    matched_rule_id: None,
                    matched_rule_name: Some("global_cli_zero_pollution_hardline".to_owned()),
                    origin: Some(PolicyOrigin::BuiltinHardline),
                    reason: format!(
                        "patch path '{raw}' targets protected global credential/CLI config '{forbidden}'"
                    ),
                };
            }
        }
    }

    // 2. Evaluate user/session PatchPath rules with strict `Deny > Ask > Allow`.
    let mut matched_deny: Option<&PolicyRule> = None;
    let mut matched_ask: Option<&PolicyRule> = None;
    let mut matched_allow: Option<&PolicyRule> = None;

    // Only an explicit grant can skip an interactive harness prompt. Every
    // path (including both sides of a rename and resolved links) must be covered.
    let mut covered = vec![false; paths.len()];
    for rule in rules {
        if !rule.enabled || rel_paths.is_empty() {
            continue;
        }
        let PolicyTarget::PatchPath { path_glob } = &rule.target else {
            continue;
        };
        // Compile once per rule, even for a large patch.
        let matches = Glob::new(path_glob, true).map(|glob| {
            if rule.effect != PolicyEffect::Allow {
                return paths.iter().any(|path| glob.matches(path));
            }
            let mut matched = false;
            for (path, allowed) in paths.iter().zip(&mut covered) {
                if !*allowed && glob.matches(path) {
                    *allowed = true;
                    matched = true;
                }
            }
            matched
        });
        if !rule_matches(rule, matches) {
            continue;
        }
        match rule.effect {
            PolicyEffect::Deny => matched_deny.get_or_insert(rule),
            PolicyEffect::Ask => matched_ask.get_or_insert(rule),
            PolicyEffect::Allow => matched_allow.get_or_insert(rule),
        };
    }

    if let Some(r) = matched_deny {
        return decision_from_rule(r, "patch path blocked by guardrail policy");
    }
    if let Some(r) = matched_ask {
        return decision_from_rule(r, "patch path requires confirmation by guardrail policy");
    }
    if let Some(r) = matched_allow
        && covered.into_iter().all(|allowed| allowed)
    {
        return decision_from_rule(r, "patch paths allowed by guardrail policy");
    }
    PolicyDecision {
        effect: PolicyEffect::Allow,
        matched_rule_id: None,
        matched_rule_name: None,
        origin: None,
        reason: "patch paths clear of hardlines and deny rules".to_owned(),
    }
}

/// Pure, deterministic CommandExec guardrail evaluator combining `DefaultRiskAnalyzer` hard
/// blacklist with `policy_rules` under strict `Deny > Ask > Allow`.
#[must_use]
pub fn evaluate_command_pure(
    command: &str,
    cwd: Option<&Path>,
    workspace_root: Option<&Path>,
    rules: &[PolicyRule],
) -> PolicyDecision {
    evaluate_command_scoped(command, cwd, workspace_root, rules, "")
}

fn evaluate_command_scoped(
    command: &str,
    cwd: Option<&Path>,
    workspace_root: Option<&Path>,
    rules: &[PolicyRule],
    harness: &str,
) -> PolicyDecision {
    let cwd_str = cwd.map(|p| p.to_string_lossy().replace('\\', "/"));

    let mut matched_deny: Option<&PolicyRule> = None;
    let mut matched_ask: Option<&PolicyRule> = None;
    let mut matched_allow: Option<&PolicyRule> = None;

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let PolicyTarget::CommandExec {
            command_pattern,
            cwd_glob,
            harness_id,
        } = &rule.target
        else {
            continue;
        };
        if rule.origin == PolicyOrigin::SessionAllowSimilar {
            // A literal verb and directory granted for one command cannot grant a prefix,
            // a wildcard directory, or a second shell command.
            if harness.is_empty()
                || harness_id.as_deref() != Some(harness)
                || cwd_glob.is_none()
                || cwd_glob.as_deref() != cwd.and_then(Path::to_str)
                || !session_command_verb(command)
                    .is_some_and(|verb| command_pattern.strip_suffix('*') == Some(verb.as_str()))
            {
                continue;
            }
        } else if !rule_matches(rule, command_matches(command_pattern, command)) {
            continue;
        }
        if rule.origin != PolicyOrigin::SessionAllowSimilar
            && let Some(cg) = cwd_glob
            && !cg.trim().is_empty()
        {
            let Some(ref actual_cwd) = cwd_str else {
                continue;
            };
            if !rule_matches(rule, glob_match(cg, actual_cwd, true)) {
                continue;
            }
        }
        match rule.effect {
            PolicyEffect::Deny => {
                if matched_deny.is_none() {
                    matched_deny = Some(rule);
                }
            }
            PolicyEffect::Ask => {
                if matched_ask.is_none() {
                    matched_ask = Some(rule);
                }
            }
            PolicyEffect::Allow => {
                if matched_allow.is_none() {
                    matched_allow = Some(rule);
                }
            }
        }
    }

    // Precedence 1: Any matching Deny rule ALWAYS wins (`Deny > Ask > Allow`).
    if let Some(r) = matched_deny {
        return decision_from_rule(r, "command blocked by guardrail policy");
    }

    // Precedence 2: BuiltinHardline via `DefaultRiskAnalyzer` — destructive/blacklisted commands
    // can NEVER be auto-allowed by any `Allow` or `SessionAllowSimilar` rule!
    let risk = DefaultRiskAnalyzer::evaluate_deterministic(workspace_root, command, None);
    if risk.hard_blocked || risk.tier == RiskTier::Destructive {
        return PolicyDecision {
            effect: PolicyEffect::Ask,
            matched_rule_id: None,
            matched_rule_name: risk
                .matched_rule
                .or_else(|| Some("risk_hardline".to_owned())),
            origin: Some(PolicyOrigin::BuiltinHardline),
            reason: risk.rationale,
        };
    }

    // Precedence 3: Explicit `Ask` rule beats `Allow`.
    if let Some(r) = matched_ask {
        return decision_from_rule(r, "command requires confirmation by guardrail policy");
    }

    // Precedence 4: Matching explicit `Allow` / `SessionAllowSimilar` rule.
    if let Some(r) = matched_allow {
        return decision_from_rule(r, "command allowed by guardrail policy");
    }

    // Default: defer to caller's normal permission flow (`Ask`).
    PolicyDecision {
        effect: PolicyEffect::Ask,
        matched_rule_id: None,
        matched_rule_name: None,
        origin: None,
        reason: "no explicit command guardrail matched".to_owned(),
    }
}

/// Static evidence only. A literal operand may be read or written, so a protected
/// path requires a Gate check. Actual patch writes still enforce Deny at apply time.
fn protected_operand_reason(
    command: &str,
    root: Option<&Path>,
    rules: &[PolicyRule],
) -> Option<String> {
    if !rules.iter().any(|r| {
        r.enabled
            && matches!(r.target, PolicyTarget::PatchPath { .. })
            && r.effect != PolicyEffect::Allow
    }) {
        return None;
    }
    let words = shell_words::split(command).ok()?;
    let paths: Vec<String> = words
        .iter()
        .skip(1)
        .filter_map(|word| {
            let arg = word
                .rsplit_once('>')
                .map_or(word.as_str(), |(_, dest)| dest);
            let arg = if arg.starts_with('-') {
                arg.split_once('=')?.1
            } else {
                arg
            };
            if arg.is_empty()
                || arg.contains("://")
                || arg.contains(['$', '`'])
                || matches!(arg, "&&" | "|" | ";")
            {
                return None;
            }
            let path = Path::new(arg);
            let relative = if path.is_absolute() {
                path.strip_prefix(root?).ok()?
            } else {
                path
            };
            Some(relative.to_str()?.to_owned())
        })
        .collect();
    if paths.is_empty() {
        return None;
    }
    let decision = evaluate_patch_paths_pure(&paths, root, rules);
    (decision.effect != PolicyEffect::Allow).then_some(decision.reason)
}

/// Layer 2 (`L0 infra`) Workflow static safety validator layered cleanly atop
/// `legato-protocol::WorkflowDef::validate()`:
/// - Superimposes `DefaultRiskAnalyzer` + workspace `PolicyRule` (`CommandExec` / `PatchPath`)
/// - Emits `Error` for any Command node explicitly `Deny`ed by workspace policy
/// - Emits `InsertGateBefore { node_id }` for any `DefaultRiskAnalyzer` hard-blocked or `Ask`-guarded
///   Command node reachable without passing through a `Gate`
/// - Optionally elevates high-risk Gate-bypass `Warning`s to hard-blocking `Error`s when workspace
///   `strict_workflow_safety` is enabled.
#[must_use]
pub fn validate_workflow_with_policy(
    def: &WorkflowDef,
    evaluator: &PolicyEvaluator,
    workspace_id: Option<&str>,
    workspace_root: Option<&Path>,
) -> WorkflowValidation {
    let mut val = def.validate();
    let strict = workspace_id
        .map(|wid| evaluator.store().get_workspace_strict_workflow_safety(wid))
        .transpose();
    let rules = evaluator
        .store()
        .list_effective_policy_rules(workspace_id, None, None);
    let (Ok(strict), Ok(rules)) = (strict, rules) else {
        val.valid = false;
        val.topological_order.clear();
        val.issues.push(WorkflowIssue::error(
            ErrorCode::InternalError,
            None,
            "Unable to read workflow guardrails".to_owned(),
        ));
        return val;
    };
    let strict_block = strict.unwrap_or_default();

    let bypass_paths = if !val.topological_order.is_empty() {
        def.find_gate_free_reachability(&val.topological_order)
    } else {
        std::collections::HashMap::new()
    };

    for node in &def.nodes {
        if node.kind != NodeKind::Command {
            continue;
        }
        let Some(cmd) = node
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        else {
            continue;
        };

        let policy_dec = evaluate_command_pure(cmd, workspace_root, workspace_root, &rules);
        if policy_dec.effect == PolicyEffect::Deny {
            // An approval cannot fix a hard denial. Keep independent graph diagnostics.
            val.issues.retain(|issue| {
                !matches!(&issue.suggested_fix, Some(WorkflowSuggestedFix::InsertGateBefore { node_id }) if node_id == &node.id)
            });
            val.issues.push(WorkflowIssue::error(
                ErrorCode::Unauthorized,
                Some(node.id.clone()),
                format!(
                    "command node '{}' (`{cmd}`) is blocked by guardrail policy: {}",
                    node.id, policy_dec.reason
                ),
            ));
            continue;
        }

        let gate_reason = if policy_dec.effect == PolicyEffect::Ask && policy_dec.origin.is_some() {
            Some(policy_dec.reason)
        } else {
            protected_operand_reason(cmd, workspace_root, &rules)
        };
        if let (Some(reason), Some(path)) = (gate_reason, bypass_paths.get(node.id.as_str())) {
            let already_reported = val.issues.iter().any(|i| {
                i.node_id.as_deref() == Some(node.id.as_str())
                    && matches!(
                        i.suggested_fix,
                        Some(WorkflowSuggestedFix::InsertGateBefore { .. })
                    )
            });
            if !already_reported {
                val.issues.push(WorkflowIssue {
                    code: ErrorCode::WorkflowInvalid,
                    severity: if strict_block {
                        WorkflowIssueSeverity::Error
                    } else {
                        WorkflowIssueSeverity::Warning
                    },
                    node_id: Some(node.id.clone()),
                    detail: format!(
                        "policy/risk check flagged node '{}' (`{cmd}`: {}) reachable without a Gate (bypass path: {})",
                        node.id,
                        reason,
                        path.join(" -> ")
                    ),
                    suggested_fix: Some(WorkflowSuggestedFix::InsertGateBefore {
                        node_id: node.id.clone(),
                    }),
                });
            }
        }
    }

    if strict_block {
        for issue in &mut val.issues {
            if matches!(
                issue.suggested_fix,
                Some(WorkflowSuggestedFix::InsertGateBefore { .. })
            ) {
                issue.severity = WorkflowIssueSeverity::Error;
            }
        }
    }

    let has_error = val
        .issues
        .iter()
        .any(|i| i.severity == WorkflowIssueSeverity::Error);
    val.valid = !has_error;
    if has_error {
        val.topological_order.clear();
    }
    val
}

fn code_destination(value: &Value) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, item)| {
            let key = key.to_ascii_lowercase();
            [
                "url",
                "uri",
                "endpoint",
                "path",
                "command",
                "cmd",
                "script",
                "shell",
                "filename",
                "directory",
                "cwd",
                "executable",
            ]
            .iter()
            .any(|suffix| key.ends_with(suffix))
                || code_destination(item)
        }),
        Value::Array(items) => items.iter().any(code_destination),
        Value::String(text) => {
            text.contains("://") || text.starts_with(['/', '~']) || text.contains("../")
        }
        _ => false,
    }
}

fn policy_unavailable() -> PolicyDecision {
    PolicyDecision {
        effect: PolicyEffect::Deny,
        matched_rule_id: None,
        matched_rule_name: Some("policy_unavailable".to_owned()),
        origin: Some(PolicyOrigin::BuiltinHardline),
        reason: "Could not load guardrail rules".to_owned(),
    }
}

fn decision_from_rule(rule: &PolicyRule, fallback_reason: &str) -> PolicyDecision {
    PolicyDecision {
        effect: rule.effect,
        matched_rule_id: Some(rule.id.clone()),
        matched_rule_name: Some(rule.name.clone()),
        origin: Some(rule.origin),
        reason: rule
            .reason
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("{}: {}", rule.name, fallback_reason)),
    }
}

// A missing field is a definite non-match. A malformed pattern or ambiguous authority
// is indeterminate: it must neither grant permission nor bypass a Deny or Ask rule.
fn rule_matches(rule: &PolicyRule, result: Option<bool>) -> bool {
    result.unwrap_or(rule.effect != PolicyEffect::Allow)
}

fn eval_arg_condition(arguments: &Value, cond: &ArgCondition) -> Option<bool> {
    let Some(field) = resolve_json_field(arguments, &cond.json_path) else {
        return Some(false);
    };
    let text = match field {
        Value::String(s) => Cow::Borrowed(s.as_str()),
        _ if cond.op == ArgConditionOp::HostIn => return None,
        other => Cow::Owned(other.to_string()),
    };
    Some(match cond.op {
        ArgConditionOp::Equals => text == cond.value,
        ArgConditionOp::StartsWith => text.starts_with(&cond.value),
        ArgConditionOp::Contains => text.contains(&cond.value),
        ArgConditionOp::NotContains => !text.contains(&cond.value),
        ArgConditionOp::Regex => {
            if cond.value.is_empty() || cond.value.len() > MAX_PATTERN_BYTES {
                return None;
            }
            bounded_regex(&cond.value)?.is_match(&text)
        }
        ArgConditionOp::HostIn => host_in(&text, &cond.value)?,
    })
}

fn resolve_json_field<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('/') {
        return root.pointer(trimmed);
    }
    let mut cur = root;
    for seg in trimmed.split('.') {
        cur = match cur {
            Value::Object(map) => map.get(seg)?,
            Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// Accept DNS names (ASCII or punycode) and canonical IP literals. Reject ambiguous
/// numeric forms such as 127.1 and 0x7f000001 that URL clients can interpret as IPv4.
fn canonical_host(host: &str) -> Option<String> {
    if let Some(bracketed) = host.strip_prefix('[') {
        let ip = bracketed.strip_suffix(']')?.parse::<Ipv6Addr>().ok()?;
        return Some(ip.to_canonical().to_string());
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip.to_canonical().to_string());
    }
    let last = host.rsplit('.').next()?;
    if host.len() > 253
        || last.bytes().all(|b| b.is_ascii_digit())
        || last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

fn extract_url_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Ok(ip) = raw.parse::<Ipv6Addr>() {
        return Some(ip.to_canonical().to_string());
    }
    let rest = match raw.split_once(':') {
        Some((scheme, rest))
            if ["http", "https", "ws", "wss"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s)) =>
        {
            rest.strip_prefix("//")?
        }
        _ => raw.strip_prefix("//").unwrap_or(raw),
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    // Backslashes have conflicting authority/path semantics across URL parsers.
    if authority.contains('\\') || authority.len() > MAX_PATTERN_BYTES {
        return None;
    }
    let parsed = authority.parse::<Authority>().ok()?;
    let host_port = authority.rsplit('@').next()?;
    let trailing = host_port.strip_prefix(parsed.host())?;
    if !trailing.is_empty() {
        let port = trailing.strip_prefix(':')?;
        if !port.bytes().all(|b| b.is_ascii_digit()) || parsed.port_u16().is_none() {
            return None;
        }
    }
    canonical_host(parsed.host())
}

fn host_in(raw: &str, list: &str) -> Option<bool> {
    if list.len() > MAX_PATTERN_BYTES
        || list
            .trim_matches(|c: char| c.is_whitespace() || c == ',')
            .is_empty()
    {
        return None;
    }
    let host = extract_url_host(raw)?;
    let mut matched = false;
    for entry in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(suffix) = entry.strip_prefix("*.") {
            let domain = canonical_host(suffix)?;
            if domain.parse::<IpAddr>().is_ok() {
                return None;
            }
            matched |= host
                .strip_suffix(&domain)
                .is_some_and(|prefix| prefix.ends_with('.'));
        } else {
            matched |= host == canonical_host(entry)?;
        }
    }
    Some(matched)
}

fn command_matches(pattern: &str, command: &str) -> Option<bool> {
    let pat = pattern.trim();
    if pat.is_empty() {
        return Some(false);
    }
    if pat.contains(['*', '?']) {
        glob_match(pat, command.trim(), false)
    } else {
        Some(command.to_lowercase().contains(&pat.to_lowercase()))
    }
}

const MAX_PATTERN_BYTES: usize = 4096;

/// One automata search, including for unanchored patterns. Bound parser depth, expanded
/// repetitions and DFA cache, never truncate the argument (a forbidden suffix matters).
fn bounded_regex(pattern: &str) -> Option<Regex> {
    RegexBuilder::new(pattern)
        .nest_limit(64)
        .size_limit(256 * 1024)
        .dfa_size_limit(512 * 1024)
        .dot_matches_new_line(true)
        .build()
        .ok()
}

enum Glob<'a> {
    Any,
    Literal(&'a str),
    Pattern(Regex),
}

impl<'a> Glob<'a> {
    fn new(pattern: &'a str, path: bool) -> Option<Self> {
        if pattern == "*" || pattern == "**" {
            return Some(Self::Any);
        }
        if !pattern.contains(['*', '?']) {
            return Some(Self::Literal(pattern));
        }
        if pattern.len() > MAX_PATTERN_BYTES {
            return None;
        }
        // Preserve separator-free globs (e.g. *.pem). Only path patterns containing
        // a slash give single wildcards segment semantics, even alongside a `**`.
        let segmented = path && pattern.contains('/');
        let mut expr = String::from(r"\A");
        let mut chars = pattern.char_indices().peekable();
        while let Some((i, ch)) = chars.next() {
            match ch {
                '*' => {
                    let mut recursive = false;
                    while chars.next_if(|&(_, c)| c == '*').is_some() {
                        recursive = true;
                    }
                    if segmented
                        && recursive
                        && (i == 0 || pattern[..i].ends_with('/'))
                        && chars.next_if(|&(_, c)| c == '/').is_some()
                    {
                        expr.push_str("(?:.*/)?"); // zero or more complete directories
                    } else if segmented && !recursive {
                        expr.push_str("[^/]*");
                    } else {
                        expr.push_str(".*");
                    }
                }
                '?' => expr.push_str(if segmented { "[^/]" } else { "." }),
                c if c.is_ascii_alphabetic() => {
                    expr.extend(['[', c.to_ascii_lowercase(), c.to_ascii_uppercase(), ']']);
                }
                c => expr.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
            }
        }
        expr.push_str(r"\z");
        Some(Self::Pattern(bounded_regex(&expr)?))
    }

    fn matches(&self, text: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Literal(literal) => literal.eq_ignore_ascii_case(text),
            Self::Pattern(regex) => regex.is_match(text),
        }
    }
}

fn glob_match(pattern: &str, text: &str, path: bool) -> Option<bool> {
    Some(Glob::new(pattern, path)?.matches(text))
}

pub(crate) fn session_command_verb(command: &str) -> Option<String> {
    if command.trim().is_empty()
        || command.contains([';', '&', '|', '`', '$', '\n', '\r', '<', '>', '(', ')'])
    {
        return None;
    }
    let mut parts = command.split_whitespace();
    let first = parts.next()?;
    // A wrapper, script interpreter or assignment does not identify the delegated
    // operation. Keep those requests interactive, including absolute paths.
    let simple = |word: &str| {
        !word.is_empty()
            && !word.starts_with('-')
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    if !simple(first)
        || first.starts_with("python")
        || matches!(
            first,
            "sh" | "bash"
                | "dash"
                | "zsh"
                | "fish"
                | "ksh"
                | "env"
                | "sudo"
                | "doas"
                | "su"
                | "command"
                | "exec"
                | "eval"
                | "source"
                | "."
                | "xargs"
                | "node"
                | "deno"
                | "bun"
                | "perl"
                | "ruby"
                | "osascript"
                | "pwsh"
                | "powershell"
                | "cmd"
        )
    {
        return None;
    }
    if matches!(
        first,
        "git" | "cargo" | "npm" | "pnpm" | "yarn" | "docker" | "kubectl"
    ) {
        let subcommand = parts.next()?;
        return simple(subcommand).then(|| format!("{first} {subcommand}"));
    }
    Some(first.to_owned())
}

// Length framing preserves scope boundaries even for punctuation and long shared prefixes.
fn grant_id(kind: &str, parts: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in parts {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("pol_sim_{kind}_{:x}", digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn code_review_preserves_surface_denials_and_never_grants_destinations()
    -> Result<(), legato_db::DbError> {
        let policy = PolicyEvaluator::new(Store::open_in_memory()?);
        let args = json!({"nested":[{"targetUrl":"https://example.invalid"}]});
        for surface in [
            ActionSurface::Cron,
            ActionSurface::AgentMcp,
            ActionSurface::DesktopUi,
        ] {
            let mut ctx = PolicyEvalContext {
                action_surface: surface,
                ..Default::default()
            };
            let direct = policy.evaluate_mcp_tool("s", "demo", "read", &args, &ctx);
            assert_eq!(direct.effect, PolicyEffect::Allow);
            for base in [McpApprovalPolicy::Auto, McpApprovalPolicy::Ask] {
                ctx.base_approval = base;
                let code = policy.evaluate_code_tool("s", "demo", "read", &args, &ctx);
                assert_eq!(code.effect, PolicyEffect::Ask);
                assert_eq!(code.origin, Some(PolicyOrigin::BuiltinHardline));
            }
            ctx.tool_risk_class = ToolRiskClass::Destructive;
            ctx.surface_policy.cron_allow_destructive = false;
            ctx.surface_policy.agent_mcp_allow_destructive = false;
            ctx.base_approval = McpApprovalPolicy::Auto;
            let normal = policy.evaluate_mcp_tool("s", "demo", "delete", &json!({}), &ctx);
            assert_eq!(
                policy.evaluate_code_tool("s", "demo", "delete", &json!({}), &ctx),
                normal
            );
            if surface == ActionSurface::Cron {
                assert_eq!(normal.effect, PolicyEffect::Deny);
            }
            ctx.schema_quarantined = true;
            assert_eq!(
                policy
                    .evaluate_code_tool("s", "demo", "fetch", &args, &ctx)
                    .effect,
                PolicyEffect::Deny
            );
        }
        Ok(())
    }

    fn condition(op: ArgConditionOp, value: &str) -> ArgCondition {
        ArgCondition {
            json_path: "args.0.value".into(),
            op,
            value: value.into(),
        }
    }

    fn rule(effect: PolicyEffect, target: PolicyTarget) -> PolicyRule {
        PolicyRule {
            id: "test".into(),
            name: "test".into(),
            effect,
            scope: PolicyScope::Global,
            origin: PolicyOrigin::UserConfigured,
            target,
            enabled: true,
            reason: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn regex_keeps_negated_classes_and_escaped_metacharacters() {
        for (pattern, positive, negative) in [
            (r"(?i)^id:\S+$", "ID:X", "ID: "),
            (r"(?i)^id:\D+$", "ID:X", "ID:1"),
            (r"(?i)^id:\W+$", "ID:!", "ID:_"),
            (r"(?i)^(foo|bar)\|\d+\$$", "BAR|42$", "foo|42"),
            (r"(?i)drop\s+table", "x DROP\nTABLE data", "table"),
        ] {
            let cond = condition(ArgConditionOp::Regex, pattern);
            for (input, expected) in [(positive, true), (negative, false)] {
                let args = json!({"args":[{"value":input}]});
                assert_eq!(
                    eval_arg_condition(&args, &cond),
                    Some(expected),
                    "{pattern} on {input}"
                );
            }
        }
    }

    #[test]
    fn unanchored_search_checks_long_nonmatches_and_late_suffixes() {
        let mut input = "a".repeat(256 * 1024);
        let mut cond = condition(ArgConditionOp::Regex, r"(a+)+Z$");
        cond.json_path = "/a~1b/0".into();
        for expected in [false, true] {
            assert_eq!(
                eval_arg_condition(&json!({"a/b":[input]}), &cond),
                Some(expected)
            );
            input.push('Z');
        }
    }

    #[test]
    fn host_in_compares_complete_dns_labels_and_ip_literals() {
        let list = "prod.example, *.Internal., [::1], 192.0.2.1";
        for input in [
            "HTTPS://user:p@PROD.EXAMPLE.:443/q",
            "//a.b.internal?x",
            "wSs://a.internal#x",
            "192.0.2.1:80",
            "https://[::ffff:192.0.2.1]/",
            "http://[0:0:0:0:0:0:0:1]:8000/",
        ] {
            assert_eq!(host_in(input, list), Some(true), "{input}");
        }
        for input in [
            "https://prod.example@other.test/",
            "internal",
            "notinternal",
            "a.internal.evil",
            "https://other.test/?q=prod.example",
        ] {
            assert_eq!(host_in(input, list), Some(false), "{input}");
        }
        for input in [
            "http://[::1]junk",
            "https://prod.example:bad",
            "https://prod.example:65536",
            r"http://other.test\@prod.example",
            "http://.internal",
            "//a..internal",
            "http://127.1",
            "http://0x7f000001",
            "https://%70rod.example",
        ] {
            assert_eq!(host_in(input, list), None, "{input}");
        }
    }

    #[test]
    fn invalid_or_oversized_conditions_cannot_grant_or_downgrade_policy() {
        let oversized = "a".repeat(MAX_PATTERN_BYTES + 1);
        for cond in [
            condition(ArgConditionOp::Regex, "["),
            condition(ArgConditionOp::Regex, r"a{10000000}"),
            condition(ArgConditionOp::Regex, &oversized),
            condition(ArgConditionOp::HostIn, "safe.example"),
        ] {
            let args = json!({"args":[{"value":"https://safe.example:bad/"}]});
            assert_eq!(eval_arg_condition(&args, &cond), None);
            assert_eq!(eval_arg_condition(&json!({}), &cond), Some(false));
            for effect in [PolicyEffect::Allow, PolicyEffect::Ask, PolicyEffect::Deny] {
                let rule = rule(
                    effect,
                    PolicyTarget::McpTool {
                        server_id: "*".into(),
                        tool_pattern: "*".into(),
                        arg_conditions: vec![cond.clone()],
                    },
                );
                let ctx = PolicyEvalContext {
                    base_approval: if effect == PolicyEffect::Allow {
                        McpApprovalPolicy::Ask
                    } else {
                        McpApprovalPolicy::Auto
                    },
                    ..Default::default()
                };
                let decision = evaluate_mcp_rules_pure("s", "slug", "fetch", &args, &ctx, &[rule]);
                assert_eq!(decision.effect, effect.max(PolicyEffect::Ask));
            }
        }
    }

    #[test]
    fn glob_separators_are_local_to_each_wildcard() {
        for (pattern, path, expected) in [
            ("**/*.rs", "lib.rs", true),
            ("src/**/test?.rs", "src/a/test字.RS", true),
            ("src/**/test?.rs", "src/test/.rs", false),
            ("src/**/test*.rs", "src/test/a.rs", false),
            ("src/**/test*.rs", "src/test.rs", true),
            ("src/*/x", "src/a/b/x", false),
            ("src/[x]+.rs*", "src/[x]+.rs", true),
            ("src/[x]+.rs*", "src/xxx.rs", false),
        ] {
            assert_eq!(
                glob_match(pattern, path, true),
                Some(expected),
                "{pattern} on {path}"
            );
        }
        assert_eq!(
            command_matches("cat /tmp/*", "cat /tmp/sub/file"),
            Some(true)
        );
        assert_eq!(
            glob_match("*a*a*b", &"a".repeat(128 * 1024), false),
            Some(false)
        );
        assert_eq!(
            glob_match(&"*a".repeat(MAX_PATTERN_BYTES), "a", false),
            None
        );
        let deny = rule(
            PolicyEffect::Deny,
            PolicyTarget::PatchPath {
                path_glob: "prod/**/*.key".into(),
            },
        );
        assert_eq!(
            evaluate_patch_paths_pure(&["./prod//./a.key".into()], None, &[deny]).effect,
            PolicyEffect::Deny
        );
    }

    #[test]
    fn session_verbs_require_an_identifiable_operation() {
        for cmd in [
            "sh -c 'echo yes'",
            "/bin/zsh -lc true",
            "python3 -c pass",
            "env echo hi",
            "git -C elsewhere push",
            "NAME=value cargo test",
            "cargo",
        ] {
            assert_eq!(session_command_verb(cmd), None, "{cmd}");
        }
        assert_eq!(
            session_command_verb("cargo test --lib").as_deref(),
            Some("cargo test")
        );
    }

    #[test]
    fn workflow_checks_quoted_operands_options_and_redirects() {
        let rules = [rule(
            PolicyEffect::Deny,
            PolicyTarget::PatchPath {
                path_glob: "prod/**".into(),
            },
        )];
        for cmd in [
            "cat 'prod/key file'",
            "writer --file=./prod/config",
            "echo hello >prod/out",
        ] {
            assert!(
                protected_operand_reason(cmd, None, &rules).is_some(),
                "{cmd}"
            );
        }
        assert!(protected_operand_reason("cargo test --workspace", None, &rules).is_none());
    }

    #[test]
    fn session_grants_never_expand_literal_identifiers_or_verb_prefixes() {
        let mut grant = rule(
            PolicyEffect::Allow,
            PolicyTarget::McpTool {
                server_id: "s".into(),
                tool_pattern: "read*".into(),
                arg_conditions: vec![],
            },
        );
        grant.origin = PolicyOrigin::SessionAllowSimilar;
        let ctx = PolicyEvalContext {
            base_approval: McpApprovalPolicy::Ask,
            ..Default::default()
        };
        for (server, tool, effect) in [
            ("s", "read*", PolicyEffect::Allow),
            ("s", "read_all", PolicyEffect::Ask),
            ("other", "read*", PolicyEffect::Ask),
        ] {
            assert_eq!(
                evaluate_mcp_rules_pure(
                    server,
                    "s",
                    tool,
                    &json!({}),
                    &ctx,
                    std::slice::from_ref(&grant)
                )
                .effect,
                effect
            );
        }
        let agent_ctx = PolicyEvalContext {
            action_surface: ActionSurface::AgentMcp,
            tool_risk_class: ToolRiskClass::Destructive,
            ..Default::default()
        };
        assert_eq!(
            evaluate_mcp_rules_pure(
                "s",
                "s",
                "read*",
                &json!({}),
                &agent_ctx,
                std::slice::from_ref(&grant)
            )
            .effect,
            PolicyEffect::Ask
        );
        grant.target = PolicyTarget::CommandExec {
            command_pattern: "cargo test*".into(),
            cwd_glob: Some("/repo*".into()),
            harness_id: Some("claude".into()),
        };
        for (cmd, dir) in [
            ("cargo testing", "/repo*"),
            ("cargo test && echo x", "/repo*"),
            ("cargo test", "/repo2"),
        ] {
            assert_eq!(
                evaluate_command_scoped(
                    cmd,
                    Some(Path::new(dir)),
                    None,
                    std::slice::from_ref(&grant),
                    "claude",
                )
                .effect,
                PolicyEffect::Ask
            );
        }
    }

    #[test]
    fn deny_always_beats_allow_and_quarantine_cannot_be_bypassed() {
        let allow_rule = PolicyRule {
            id: "r_allow".to_owned(),
            name: "Allow everything".to_owned(),
            effect: PolicyEffect::Allow,
            scope: PolicyScope::Global,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::McpTool {
                server_id: "*".to_owned(),
                tool_pattern: "*".to_owned(),
                arg_conditions: Vec::new(),
            },
            enabled: true,
            reason: None,
            created_at: 1,
            updated_at: 1,
        };
        let deny_rule = PolicyRule {
            id: "r_deny".to_owned(),
            name: "Deny prod host".to_owned(),
            effect: PolicyEffect::Deny,
            scope: PolicyScope::Global,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::McpTool {
                server_id: "srv1".to_owned(),
                tool_pattern: "http_*".to_owned(),
                arg_conditions: vec![ArgCondition {
                    json_path: "url".to_owned(),
                    op: ArgConditionOp::HostIn,
                    value: "prod.example.com,*.internal".to_owned(),
                }],
            },
            enabled: true,
            reason: Some("production host forbidden".to_owned()),
            created_at: 2,
            updated_at: 2,
        };

        let ctx = PolicyEvalContext::default();
        let dec = evaluate_mcp_rules_pure(
            "srv1",
            "web",
            "http_fetch",
            &json!({ "url": "https://api.internal/v1/drop" }),
            &ctx,
            &[allow_rule.clone(), deny_rule],
        );
        assert_eq!(dec.effect, PolicyEffect::Deny);

        // Quarantined schema MUST be Denied even with wildcard Allow!
        let q_ctx = PolicyEvalContext {
            schema_quarantined: true,
            schema_quarantine_reason: Some("drifted"),
            ..PolicyEvalContext::default()
        };
        let q_dec = evaluate_mcp_rules_pure(
            "srv1",
            "web",
            "http_fetch",
            &json!({ "url": "https://safe.example.com" }),
            &q_ctx,
            &[allow_rule],
        );
        assert_eq!(q_dec.effect, PolicyEffect::Deny);
        assert_eq!(q_dec.origin, Some(PolicyOrigin::BuiltinHardline));
    }

    #[cfg(unix)]
    #[test]
    fn new_patch_files_respect_symlink_boundaries_and_resolved_globs() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("prod"))?;
        symlink(tmp.path(), root.join("outside"))?;
        symlink(tmp.path().join("missing"), root.join("dangling"))?;
        symlink("prod", root.join("alias"))?;
        let deny = rule(
            PolicyEffect::Deny,
            PolicyTarget::PatchPath {
                path_glob: "prod/**".into(),
            },
        );
        for path in ["outside/new/file", "dangling/file", "alias/new/file"] {
            let dec =
                evaluate_patch_paths_pure(&[path.into()], Some(&root), std::slice::from_ref(&deny));
            assert_eq!(dec.effect, PolicyEffect::Deny, "{path}");
        }
        assert_eq!(
            evaluate_patch_paths_pure(&["src/new/file".into()], Some(&root), &[deny]).effect,
            PolicyEffect::Allow
        );
        Ok(())
    }

    #[test]
    fn patch_path_hardlines_block_traversal_and_global_cli_configs() {
        let allow_all = PolicyRule {
            id: "r_allow_all".to_owned(),
            name: "Allow all patches".to_owned(),
            effect: PolicyEffect::Allow,
            scope: PolicyScope::Global,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::PatchPath {
                path_glob: "**".to_owned(),
            },
            enabled: true,
            reason: None,
            created_at: 1,
            updated_at: 1,
        };
        assert_eq!(
            evaluate_patch_paths_pure(
                &["../etc/passwd".to_owned()],
                None,
                std::slice::from_ref(&allow_all)
            )
            .effect,
            PolicyEffect::Deny
        );
        assert_eq!(
            evaluate_patch_paths_pure(&[".claude/settings.json".to_owned()], None, &[allow_all])
                .effect,
            PolicyEffect::Deny
        );
    }
}
