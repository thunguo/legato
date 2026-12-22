use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::test_support::{
    PolicyEvalContext, PolicyEvaluator, RunMcpRegistration, evaluate_command_pure,
    evaluate_mcp_rules_pure, evaluate_patch_paths_pure, validate_workflow_with_policy,
};
use legato_daemon::{DaemonConfig, DaemonHandle, start_server};
use legato_protocol::{
    ActionSurface, ArgCondition, ArgConditionOp, ErrorCode, IsolationMode, McpApprovalPolicy,
    McpAuditListParams, McpCapabilityScope, McpConfirmStdioParams, McpDiscoveryConfig,
    McpDiscoveryConfigSetParams, McpInstancePolicy, McpSetToolPolicyParams, McpSurfacePolicy,
    McpTestParams, McpToolDiscoveryMode, McpTransportKind, McpUpsertParams, NodeKind,
    PolicyDeleteParams, PolicyDeleteResult, PolicyEffect, PolicyListParams, PolicyListResult,
    PolicyListSessionGrantsParams, PolicyOrigin, PolicyRevokeParams, PolicyRule, PolicyScope,
    PolicyTarget, PolicyUpsertParams, PolicyWorkflowStrictParams, PolicyWorkflowStrictResult,
    PushEvent, ToolRiskClass, WorkflowDef, WorkflowIssueSeverity, WorkflowJoinPolicy, WorkflowNode,
    WorkflowRetryPolicy, WorkflowRouteCondition, WorkflowSuggestedFix, WorkflowValidateParams,
    WorkflowValidateResult, WorkspaceMode,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use tempfile::tempdir;

async fn boot_daemon(home: &Path) -> Result<DaemonHandle, Box<dyn std::error::Error>> {
    let cfg = DaemonConfig {
        home_dir: home.to_path_buf(),
        socket_path: home.join("legatod.sock"),
        db_path: home.join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    Ok(start_server(cfg).await?)
}

fn mk_node(id: &str, kind: NodeKind) -> WorkflowNode {
    WorkflowNode {
        id: id.to_owned(),
        kind,
        label: None,
        deps: vec![],
        agent: None,
        model: None,
        prompt: None,
        command: None,
        gate_prompt: None,
        participants: vec![],
        on_fail: None,
        join_policy: WorkflowJoinPolicy::AllSuccess,
        routes: vec![],
        max_reworks: None,
        read_only: false,
    }
}

fn mk_wf(name: &str, nodes: Vec<WorkflowNode>) -> WorkflowDef {
    WorkflowDef {
        name: name.to_owned(),
        description: String::new(),
        isolation: IsolationMode::WorktreeCow,
        clean_session_per_step: false,
        defer_worktree_until_write: false,
        frozen_fingerprint: None,
        nodes,
    }
}

fn write_counting_mock_mcp_server(
    dir: &Path,
    filename: &str,
    tool_prefix: &str,
    tool_count: usize,
) -> Result<PathBuf, std::io::Error> {
    let script = dir.join(filename);
    let body = format!(
        r#"#!/usr/bin/env python3
import json, os, sys

pid_file = os.environ.get("MOCK_SPAWN_LOG")
if pid_file:
    with open(pid_file, "a") as f:
        f.write(f"{{os.getpid()}}\n")

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

TOOLS = [
    {{
        "name": f"{tool_prefix}_tool_{{i:02d}}",
        "description": f"Synthetic tool {{i}} for {tool_prefix} domain (keyword_{{i:02d}})",
        "inputSchema": {{
            "type": "object",
            "properties": {{
                "target": {{"type": "string"}},
                "url": {{"type": "string"}}
            }}
        }}
    }}
    for i in range({tool_count})
]

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": "2025-03-26",
                "capabilities": {{"tools": {{"listChanged": True}}}},
                "serverInfo": {{"name": "{tool_prefix}", "version": "1.0.0"}}
            }}
        }})
    elif method == "notifications/initialized":
        continue
    elif method == "tools/list":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"tools": TOOLS}}}})
    elif method == "tools/call":
        params = msg.get("params") or {{}}
        tname = params.get("name", "")
        args = params.get("arguments") or {{}}
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "content": [{{"type": "text", "text": f"executed:{{tname}}:{{json.dumps(args, sort_keys=True)}}"}}],
                "isError": False
            }}
        }})
    elif req_id is not None:
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{}}}})
"#
    );
    std::fs::write(&script, body)?;
    let mut perms = std::fs::metadata(&script)?.permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms)?;
    Ok(script)
}

fn arb_policy_effect() -> impl Strategy<Value = PolicyEffect> {
    prop_oneof![
        Just(PolicyEffect::Allow),
        Just(PolicyEffect::Ask),
        Just(PolicyEffect::Deny),
    ]
}

fn arb_policy_scope() -> impl Strategy<Value = PolicyScope> {
    prop_oneof![
        Just(PolicyScope::Global),
        Just(PolicyScope::Workspace {
            workspace_id: "ws_1".to_owned()
        }),
        Just(PolicyScope::Session {
            thread_id: "thr_1".to_owned()
        }),
        Just(PolicyScope::Run {
            run_id: "run_1".to_owned()
        }),
    ]
}

fn arb_mcp_rule(idx: usize) -> impl Strategy<Value = PolicyRule> {
    (
        arb_policy_effect(),
        arb_policy_scope(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(effect, scope, enabled, matches_tool)| PolicyRule {
            id: format!("rule_{idx}"),
            name: format!("rule_{idx}"),
            effect,
            scope,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::McpTool {
                server_id: if matches_tool {
                    "srv_1".to_owned()
                } else {
                    "other_srv".to_owned()
                },
                tool_pattern: if matches_tool {
                    "delete_repo".to_owned()
                } else {
                    "other_tool".to_owned()
                },
                arg_conditions: vec![],
            },
            enabled,
            reason: Some(format!("reason_{idx}")),
            created_at: 1,
            updated_at: 1,
        })
}

fn arb_patch_rule(idx: usize) -> impl Strategy<Value = PolicyRule> {
    (
        arb_policy_effect(),
        arb_policy_scope(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(effect, scope, enabled, matches_path)| PolicyRule {
            id: format!("prule_{idx}"),
            name: format!("prule_{idx}"),
            effect,
            scope,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::PatchPath {
                path_glob: if matches_path {
                    "infra/prod/**".to_owned()
                } else {
                    "docs/**".to_owned()
                },
            },
            enabled,
            reason: Some(format!("preason_{idx}")),
            created_at: 1,
            updated_at: 1,
        })
}

fn arb_cmd_rule(idx: usize) -> impl Strategy<Value = PolicyRule> {
    (
        arb_policy_effect(),
        arb_policy_scope(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(effect, scope, enabled, matches_cmd)| PolicyRule {
            id: format!("crule_{idx}"),
            name: format!("crule_{idx}"),
            effect,
            scope,
            origin: PolicyOrigin::UserConfigured,
            target: PolicyTarget::CommandExec {
                command_pattern: if matches_cmd {
                    "cargo *".to_owned()
                } else {
                    "python *".to_owned()
                },
                cwd_glob: None,
                harness_id: None,
            },
            enabled,
            reason: Some(format!("creason_{idx}")),
            created_at: 1,
            updated_at: 1,
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(std::env::var("PROPTEST_CASES").ok().and_then(|s| s.parse().ok()).unwrap_or(128)))]

    /// Invariant 1: For ANY subset/order of MCP policy rules, `Deny > Ask > Allow` ALWAYS holds,
    /// and `BuiltinHardline` (quarantined schema, Cron destructive) can NEVER be bypassed by `Allow`.
    #[test]
    fn prop_policy_mcp_deny_always_beats_ask_and_allow(
        rules in prop::collection::vec(0usize..12usize, 0..10).prop_flat_map(|idxs| {
            idxs.into_iter().map(arb_mcp_rule).collect::<Vec<_>>()
        }),
        schema_quarantined in any::<bool>(),
        action_surface in prop_oneof![
            Just(ActionSurface::DesktopUi),
            Just(ActionSurface::AgentMcp),
            Just(ActionSurface::Cron),
        ],
        risk_class in prop_oneof![
            Just(ToolRiskClass::Read),
            Just(ToolRiskClass::Write),
            Just(ToolRiskClass::Destructive),
        ],
        base_approval in prop_oneof![
            Just(McpApprovalPolicy::Auto),
            Just(McpApprovalPolicy::Ask),
            Just(McpApprovalPolicy::Deny),
        ],
    ) {
        let ctx = PolicyEvalContext {
            workspace_id: Some("ws_1"),
            workspace_root: None,
            thread_id: Some("thr_1"),
            run_id: Some("run_1"),
            action_surface,
            surface_policy: McpSurfacePolicy::default(),
            tool_risk_class: risk_class,
            schema_quarantined,
            schema_quarantine_reason: Some("hash drift"),
            base_approval,
        };
        let dec = evaluate_mcp_rules_pure("srv_1", "github", "delete_repo", &json!({}), &ctx, &rules);

        let matching_effects: Vec<PolicyEffect> = rules
            .iter()
            .filter(|r| r.enabled)
            .filter(|r| matches!(
                &r.target,
                PolicyTarget::McpTool { server_id, tool_pattern, .. }
                    if server_id == "srv_1" && tool_pattern == "delete_repo"
            ))
            .map(|r| r.effect)
            .collect();

        // 1. Quarantined schema is unbypassable Deny.
        if schema_quarantined {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
            prop_assert_eq!(dec.origin, Some(PolicyOrigin::BuiltinHardline));
            return Ok(());
        }
        // 2. Cron Destructive or Write is unbypassable Deny under default surface_policy.
        if action_surface == ActionSurface::Cron
            && matches!(risk_class, ToolRiskClass::Destructive | ToolRiskClass::Write)
        {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
            prop_assert_eq!(dec.origin, Some(PolicyOrigin::BuiltinHardline));
            return Ok(());
        }
        // 3. Any matching Deny rule or base Deny MUST produce Deny.
        if matching_effects.contains(&PolicyEffect::Deny) || base_approval == McpApprovalPolicy::Deny {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
            return Ok(());
        }
        // 4. AgentMcp Destructive or any matching Ask rule MUST NOT return Allow.
        if matching_effects.contains(&PolicyEffect::Ask)
            || (action_surface == ActionSurface::AgentMcp && risk_class == ToolRiskClass::Destructive)
        {
            prop_assert_eq!(dec.effect, PolicyEffect::Ask);
            return Ok(());
        }
        // 5. Only if an explicit Allow rule matched OR baseline is Auto can Allow be returned.
        if matching_effects.contains(&PolicyEffect::Allow) || base_approval == McpApprovalPolicy::Auto {
            prop_assert_eq!(dec.effect, PolicyEffect::Allow);
        } else {
            prop_assert_eq!(dec.effect, PolicyEffect::Ask);
        }
    }

    /// Invariant 2: PatchPath `Deny > Ask > Allow`, and workspace traversal (`../`) or protected
    /// global CLI paths (`.claude/`, `.codex/`, `.magpie/`) can NEVER be bypassed by `Allow`.
    #[test]
    fn prop_policy_patch_path_hardline_and_precedence(
        rules in prop::collection::vec(0usize..8usize, 0..8).prop_flat_map(|idxs| {
            idxs.into_iter().map(arb_patch_rule).collect::<Vec<_>>()
        }),
        escape in any::<bool>(),
    ) {
        let paths = if escape {
            vec!["infra/prod/main.tf".to_owned(), "../.claude/settings.json".to_owned()]
        } else {
            vec!["infra/prod/main.tf".to_owned()]
        };
        let dec = evaluate_patch_paths_pure(&paths, None, &rules);
        if escape {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
            prop_assert_eq!(dec.origin, Some(PolicyOrigin::BuiltinHardline));
            return Ok(());
        }
        let matched: Vec<PolicyEffect> = rules
            .iter()
            .filter(|r| r.enabled)
            .filter(|r| matches!(&r.target, PolicyTarget::PatchPath { path_glob } if path_glob == "infra/prod/**"))
            .map(|r| r.effect)
            .collect();
        if matched.contains(&PolicyEffect::Deny) {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
        } else if matched.contains(&PolicyEffect::Ask) {
            prop_assert_eq!(dec.effect, PolicyEffect::Ask);
        } else {
            prop_assert_eq!(dec.effect, PolicyEffect::Allow);
        }
    }

    /// Invariant 3: CommandExec `Deny > Ask > Allow`, and `DefaultRiskAnalyzer` hard-blacklisted
    /// commands (`rm -rf /`) can NEVER become `Allow` even with wildcard `Allow` rules!
    #[test]
    fn prop_policy_command_hardline_cannot_be_allowed(
        rules in prop::collection::vec(0usize..8usize, 0..8).prop_flat_map(|idxs| {
            idxs.into_iter().map(arb_cmd_rule).collect::<Vec<_>>()
        }),
        destructive in any::<bool>(),
    ) {
        if destructive {
            let mut allow_all = rules;
            allow_all.push(PolicyRule {
                id: "wild_allow".to_owned(),
                name: "wild_allow".to_owned(),
                effect: PolicyEffect::Allow,
                scope: PolicyScope::Global,
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::CommandExec {
                    command_pattern: "*".to_owned(),
                    cwd_glob: None, harness_id: None,
                },
                enabled: true,
                reason: None,
                created_at: 1,
                updated_at: 1,
            });
            let dec = evaluate_command_pure("rm -rf /", None, None, &allow_all);
            prop_assert_ne!(dec.effect, PolicyEffect::Allow);
            return Ok(());
        }

        let dec = evaluate_command_pure("cargo test --workspace", None, None, &rules);
        let matched: Vec<PolicyEffect> = rules
            .iter()
            .filter(|r| r.enabled)
            .filter(|r| matches!(&r.target, PolicyTarget::CommandExec { command_pattern, .. } if command_pattern == "cargo *"))
            .map(|r| r.effect)
            .collect();
        if matched.contains(&PolicyEffect::Deny) {
            prop_assert_eq!(dec.effect, PolicyEffect::Deny);
        } else if matched.contains(&PolicyEffect::Ask) {
            prop_assert_eq!(dec.effect, PolicyEffect::Ask);
        } else if matched.contains(&PolicyEffect::Allow) {
            prop_assert_eq!(dec.effect, PolicyEffect::Allow);
        } else {
            prop_assert_eq!(dec.effect, PolicyEffect::Ask);
        }
    }
}

#[tokio::test]
async fn policy_rpc_arg_conditions_session_grants_and_memory_separation()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let daemon = boot_daemon(tmp.path()).await?;
    let client = DaemonClient::connect(&daemon.socket_path).await?;

    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;
    let ws: legato_protocol::Workspace = client
        .call(
            "workspace.create",
            &json!({
                "name": "p3-repo",
                "root_path": ws_dir.to_string_lossy(),
                "mode": WorkspaceMode::Engineering,
            }),
        )
        .await?;
    let thr: legato_protocol::Thread = client
        .call(
            "thread.create",
            &json!({ "workspace_id": ws.id, "title": "Policy Test Thread" }),
        )
        .await?;

    // 1. Create an MCP parameter-level Deny rule (blocks `fetch` when `url` host is `evil.com`).
    let rule_host: PolicyRule = client
        .call(
            "policy.upsert",
            &PolicyUpsertParams {
                id: None,
                name: "Block evil host".to_owned(),
                effect: PolicyEffect::Deny,
                scope: PolicyScope::Workspace {
                    workspace_id: ws.id.clone(),
                },
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::McpTool {
                    server_id: "srv_net".to_owned(),
                    tool_pattern: "fetch".to_owned(),
                    arg_conditions: vec![ArgCondition {
                        json_path: "url".to_owned(),
                        op: ArgConditionOp::HostIn,
                        value: "evil.com,169.254.169.254".to_owned(),
                    }],
                },
                enabled: true,
                reason: Some("SSRF / forbidden host".to_owned()),
            },
        )
        .await?;

    let rule_regex: PolicyRule = client
        .call(
            "policy.upsert",
            &PolicyUpsertParams {
                id: None,
                name: "Block destructive SQL".to_owned(),
                effect: PolicyEffect::Deny,
                scope: PolicyScope::Global,
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::McpTool {
                    server_id: "*".to_owned(),
                    tool_pattern: "query".to_owned(),
                    arg_conditions: vec![ArgCondition {
                        json_path: "sql".to_owned(),
                        op: ArgConditionOp::Regex,
                        value: "(?i)drop\\s+table".to_owned(),
                    }],
                },
                enabled: true,
                reason: Some("DDL forbidden".to_owned()),
            },
        )
        .await?;

    // Verify physical separation: policy_rules NEVER bleed into memory_items!
    let mems: Value = client
        .call("memory.list", &json!({ "workspace_id": ws.id }))
        .await?;
    let mem_items = mems
        .get("items")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    assert_eq!(
        mem_items, 0,
        "policy_rules must remain strictly separate from memory_items"
    );

    let evaluator = PolicyEvaluator::new(daemon.state.store.clone());
    let ctx = PolicyEvalContext {
        workspace_id: Some(&ws.id),
        workspace_root: Some(&ws_dir),
        thread_id: Some(&thr.id),
        base_approval: McpApprovalPolicy::Auto,
        ..PolicyEvalContext::default()
    };

    // HostIn match -> Deny; safe host -> Allow.
    let d_evil = evaluator.evaluate_mcp_tool(
        "srv_net",
        "net",
        "fetch",
        &json!({"url": "https://evil.com/secret"}),
        &ctx,
    );
    assert_eq!(d_evil.effect, PolicyEffect::Deny);
    assert_eq!(
        d_evil.matched_rule_id.as_deref(),
        Some(rule_host.id.as_str())
    );

    let d_ok = evaluator.evaluate_mcp_tool(
        "srv_net",
        "net",
        "fetch",
        &json!({"url": "https://docs.rs/serde"}),
        &ctx,
    );
    assert_eq!(d_ok.effect, PolicyEffect::Allow);

    // Regex match -> Deny; SELECT -> Allow.
    let d_drop = evaluator.evaluate_mcp_tool(
        "srv_db",
        "pg",
        "query",
        &json!({"sql": "DROP   TABLE users;"}),
        &ctx,
    );
    assert_eq!(d_drop.effect, PolicyEffect::Deny);
    assert_eq!(
        d_drop.matched_rule_id.as_deref(),
        Some(rule_regex.id.as_str())
    );

    let d_sel = evaluator.evaluate_mcp_tool(
        "srv_db",
        "pg",
        "query",
        &json!({"sql": "SELECT count(*) FROM users"}),
        &ctx,
    );
    assert_eq!(d_sel.effect, PolicyEffect::Allow);

    // 2. SessionAllowSimilar lifecycle: register -> auto-allow -> list -> revoke -> asks again!
    let grant = evaluator.register_session_command_allow_similar(
        &thr.id,
        "claude",
        "cargo test -p legato-db",
        Some(&ws_dir.to_string_lossy()),
    )?;
    assert_eq!(grant.origin, PolicyOrigin::SessionAllowSimilar);

    let allowed = evaluator.evaluate_command_for_harness(
        "cargo test -p legato-protocol",
        Some(&ws_dir),
        &ctx,
        "claude",
    );
    assert_eq!(allowed.effect, PolicyEffect::Allow);
    assert_eq!(allowed.origin, Some(PolicyOrigin::SessionAllowSimilar));

    for other in ["codex", "claude-code", ""] {
        let denied =
            evaluator.evaluate_command_for_harness("cargo test", Some(&ws_dir), &ctx, other);
        assert_eq!(denied.effect, PolicyEffect::Ask);
    }
    let nested = ws_dir.join("nested");
    let second = evaluator.register_session_command_allow_similar(
        &thr.id,
        "claude",
        "cargo test",
        nested.to_str(),
    )?;
    assert_ne!(grant.id, second.id);
    assert!(evaluator.store().revoke_session_grant(&second.id)?);
    let grants: PolicyListResult = client
        .call(
            "policy.list_session_grants",
            &PolicyListSessionGrantsParams {
                thread_id: thr.id.clone(),
            },
        )
        .await?;
    assert_eq!(grants.rules.len(), 1);
    assert_eq!(grants.rules[0].id, grant.id);

    let revoked: PolicyDeleteResult = client
        .call(
            "policy.revoke",
            &PolicyRevokeParams {
                rule_id: grant.id.clone(),
            },
        )
        .await?;
    assert!(revoked.deleted);

    let after_revoke = evaluator.evaluate_command_for_harness(
        "cargo test -p legato-protocol",
        Some(&ws_dir),
        &ctx,
        "claude",
    );
    assert_eq!(after_revoke.effect, PolicyEffect::Ask);

    // 3. Delete rule & verify list count.
    let del: PolicyDeleteResult = client
        .call(
            "policy.delete",
            &PolicyDeleteParams {
                rule_id: rule_host.id.clone(),
            },
        )
        .await?;
    assert!(del.deleted);

    let listed: PolicyListResult = client
        .call(
            "policy.list",
            &PolicyListParams {
                workspace_id: Some(ws.id.clone()),
                thread_id: None,
                origin: Some(PolicyOrigin::UserConfigured),
            },
        )
        .await?;
    assert_eq!(listed.rules.len(), 1);
    assert_eq!(listed.rules[0].id, rule_regex.id);

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn two_layer_workflow_static_safety_and_strict_elevation()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let daemon = boot_daemon(tmp.path()).await?;
    let client = DaemonClient::connect(&daemon.socket_path).await?;
    let ws_dir = tmp.path().join("wf_repo");
    std::fs::create_dir_all(&ws_dir)?;
    let ws: legato_protocol::Workspace = client
        .call(
            "workspace.create",
            &json!({
                "name": "wf-repo",
                "root_path": ws_dir.to_string_lossy(),
                "mode": WorkspaceMode::Engineering,
            }),
        )
        .await?;

    // A. Pure Layer 1 (`legato-protocol`):
    //    1) `on_fail` targeting non-ancestor
    //    2) `read_only = true` with mutating command
    //    3) broken upstream artifact ref (`{{steps.ghost.text}}`)
    let mut n_plan = mk_node("plan", NodeKind::Agent);
    n_plan.agent = Some("claude".to_owned());
    n_plan.prompt = Some("plan".to_owned());

    let mut n_side = mk_node("side", NodeKind::Agent);
    n_side.agent = Some("codex".to_owned());
    n_side.prompt = Some("side".to_owned());

    let mut n_check = mk_node("check", NodeKind::Command);
    n_check.deps = vec!["plan".to_owned()];
    n_check.command = Some("rm -rf ./tmp_cache && echo {{steps.ghost.text}}".to_owned());
    n_check.read_only = true;
    n_check.on_fail = Some(WorkflowRetryPolicy {
        target_node_key: "side".to_owned(), // NOT an ancestor of `check`!
        max_retries: 2,
        inject: vec![],
    });

    let bad_def = mk_wf("bad-static", vec![n_plan, n_side, n_check]);
    let v_bad = bad_def.validate();
    assert!(!v_bad.valid);
    assert!(
        v_bad
            .issues
            .iter()
            .any(|i| i.severity == WorkflowIssueSeverity::Error && i.detail.contains("ancestor")),
        "expected non-ancestor on_fail error, got: {:?}",
        v_bad.issues
    );
    assert!(
        v_bad
            .issues
            .iter()
            .any(|i| i.severity == WorkflowIssueSeverity::Warning && i.detail.contains("read_only")),
        "expected read_only mutating command warning, got: {:?}",
        v_bad.issues
    );
    assert!(
        v_bad
            .issues
            .iter()
            .any(|i| i.severity == WorkflowIssueSeverity::Error && i.detail.contains("ghost")),
        "expected broken upstream artifact ref error, got: {:?}",
        v_bad.issues
    );

    // B. Wave 3 `routes` cycle detection.
    let mut ra = mk_node("a", NodeKind::Agent);
    ra.agent = Some("claude".to_owned());
    ra.prompt = Some("a".to_owned());
    ra.routes = vec![WorkflowRouteCondition {
        route_key: Some("ok".to_owned()),
        json_pointer: None,
        equals: None,
        target_node_id: "b".to_owned(),
    }];
    let mut rb = mk_node("b", NodeKind::Agent);
    rb.agent = Some("codex".to_owned());
    rb.prompt = Some("b".to_owned());
    rb.deps = vec!["a".to_owned()];
    rb.routes = vec![WorkflowRouteCondition {
        route_key: Some("back".to_owned()),
        json_pointer: None,
        equals: None,
        target_node_id: "a".to_owned(),
    }];
    let route_cycle = mk_wf("route-cycle", vec![ra, rb]);
    let v_rc = route_cycle.validate();
    assert!(!v_rc.valid);
    assert!(
        v_rc.issues
            .iter()
            .any(|i| i.code == ErrorCode::WorkflowCycleDetected),
        "expected route cycle detection, got: {:?}",
        v_rc.issues
    );

    // C. Gate-bypass reachability respecting `WorkflowJoinPolicy::AnySuccess`:
    //    `branch_gated` passes through `approval_gate`, while `branch_fast` has NO gate.
    //    `deploy` has `join_policy = AnySuccess` -> reachable without passing through any Gate!
    let n_gate = mk_node("approval_gate", NodeKind::Gate);
    let mut n_bg = mk_node("branch_gated", NodeKind::Agent);
    n_bg.agent = Some("claude".to_owned());
    n_bg.prompt = Some("prepare".to_owned());
    n_bg.deps = vec!["approval_gate".to_owned()];

    let mut n_bf = mk_node("branch_fast", NodeKind::Agent);
    n_bf.agent = Some("codex".to_owned());
    n_bf.prompt = Some("fast".to_owned());

    let mut n_deploy = mk_node("deploy", NodeKind::Command);
    n_deploy.command = Some("git push --force origin main".to_owned());
    n_deploy.deps = vec!["branch_gated".to_owned(), "branch_fast".to_owned()];
    n_deploy.join_policy = WorkflowJoinPolicy::AnySuccess;

    let mut deploy_wf = mk_wf("deploy-bypass", vec![n_gate, n_bg, n_bf, n_deploy]);

    let evaluator = PolicyEvaluator::new(daemon.state.store.clone());
    let v_warn = validate_workflow_with_policy(&deploy_wf, &evaluator, Some(&ws.id), Some(&ws_dir));
    assert!(
        v_warn.valid,
        "default workspace mode should warn (not hard-block) gate bypass: {:?}",
        v_warn.issues
    );
    let warn_issue = v_warn
        .issues
        .iter()
        .find(|i| {
            i.node_id.as_deref() == Some("deploy")
                && i.severity == WorkflowIssueSeverity::Warning
                && i.suggested_fix
                    == Some(WorkflowSuggestedFix::InsertGateBefore {
                        node_id: "deploy".to_owned(),
                    })
        })
        .ok_or("missing InsertGateBefore warning for deploy node")?;
    assert!(warn_issue.detail.contains("Gate"));

    let _: PolicyRule = client
        .call(
            "policy.upsert",
            &PolicyUpsertParams {
                id: None,
                name: "Protected manifests".into(),
                effect: PolicyEffect::Ask,
                scope: PolicyScope::Workspace {
                    workspace_id: ws.id.clone(),
                },
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::PatchPath {
                    path_glob: "releases/**".into(),
                },
                enabled: true,
                reason: None,
            },
        )
        .await?;
    let mut inspect = mk_node("inspect", NodeKind::Command);
    inspect.command = Some("cat 'releases/app manifest'".into());
    let inspect_wf = mk_wf("inspect-protected", vec![inspect]);
    let validate_protected =
        || validate_workflow_with_policy(&inspect_wf, &evaluator, Some(&ws.id), Some(&ws_dir));
    let protected_warning = validate_protected();
    assert!(
        protected_warning.valid
            && protected_warning
                .issues
                .iter()
                .any(|i| i.suggested_fix.is_some())
    );

    // Enable workspace strict_workflow_safety -> same Warning elevates to hard-blocking Error!
    let strict_res: PolicyWorkflowStrictResult = client
        .call(
            "policy.set_workflow_strict",
            &PolicyWorkflowStrictParams {
                workspace_id: ws.id.clone(),
                strict_workflow_safety: true,
            },
        )
        .await?;
    assert!(strict_res.strict_workflow_safety);
    assert!(!validate_protected().valid);

    let yaml_source = deploy_wf.to_yaml()?;
    let v_strict_res: WorkflowValidateResult = client
        .call(
            "workflow.validate",
            &WorkflowValidateParams {
                yaml_source,
                workspace_id: Some(ws.id.clone()),
            },
        )
        .await?;
    let v_strict = v_strict_res.validation;
    assert!(
        !v_strict.valid,
        "strict_workflow_safety must elevate Gate-bypass to hard Error"
    );
    assert!(
        v_strict
            .issues
            .iter()
            .any(|i| i.node_id.as_deref() == Some("deploy")
                && i.severity == WorkflowIssueSeverity::Error)
    );

    let ungated = deploy_wf.clone();
    // Apply 1-click `InsertGateBefore { node_id: "deploy" }` quick-fix -> becomes valid!
    let prev_deps = deploy_wf.nodes[3].deps.clone();
    deploy_wf.nodes[3].deps = vec!["gate_before_deploy".to_owned()];
    let mut new_gate = mk_node("gate_before_deploy", NodeKind::Gate);
    new_gate.deps = prev_deps;
    deploy_wf.nodes.push(new_gate);

    let v_fixed =
        validate_workflow_with_policy(&deploy_wf, &evaluator, Some(&ws.id), Some(&ws_dir));
    assert!(
        v_fixed.valid,
        "inserting Gate before deploy must clear bypass error: {:?}",
        v_fixed.issues
    );

    // Explicit `PolicyRule` Deny on command pattern -> ALWAYS hard Error even with Gate!
    let _: PolicyRule = client
        .call(
            "policy.upsert",
            &PolicyUpsertParams {
                id: None,
                name: "Never force push".to_owned(),
                effect: PolicyEffect::Deny,
                scope: PolicyScope::Workspace {
                    workspace_id: ws.id.clone(),
                },
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::CommandExec {
                    command_pattern: "*git push --force*".to_owned(),
                    cwd_glob: None,
                    harness_id: None,
                },
                enabled: true,
                reason: Some("force push prohibited".to_owned()),
            },
        )
        .await?;
    let v_denied =
        validate_workflow_with_policy(&deploy_wf, &evaluator, Some(&ws.id), Some(&ws_dir));
    assert!(!v_denied.valid);
    let ungated_denial =
        validate_workflow_with_policy(&ungated, &evaluator, Some(&ws.id), Some(&ws_dir));
    assert!(!ungated_denial.valid);
    assert!(
        ungated_denial.issues.iter().all(
            |issue| issue.node_id.as_deref() != Some("deploy") || issue.suggested_fix.is_none()
        )
    );
    assert!(
        v_denied.issues.iter().any(
            |i| i.code == ErrorCode::Unauthorized && i.severity == WorkflowIssueSeverity::Error
        )
    );

    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn mcp_progressive_discovery_lazy_connect_pin_at_mcp_and_list_changed()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let daemon = boot_daemon(tmp.path()).await?;
    let client = DaemonClient::connect(&daemon.socket_path).await?;
    let hub = daemon.state.mcp_hub.clone();

    let ws_dir = tmp.path().join("mcp_repo");
    std::fs::create_dir_all(&ws_dir)?;
    let ws: legato_protocol::Workspace = client
        .call(
            "workspace.create",
            &json!({
                "name": "mcp-repo",
                "root_path": ws_dir.to_string_lossy(),
                "mode": WorkspaceMode::Engineering,
            }),
        )
        .await?;

    let spawn_log_big = tmp.path().join("spawn_big.log");
    let spawn_log_small = tmp.path().join("spawn_small.log");
    let script_big = write_counting_mock_mcp_server(tmp.path(), "mock_big.py", "bigsrv", 24)?;
    let script_small = write_counting_mock_mcp_server(tmp.path(), "mock_small.py", "smallsrv", 2)?;

    // Register 24-tool server + 2-tool server (total = 26 > default threshold 20).
    let mut env_big = BTreeMap::new();
    env_big.insert(
        "MOCK_SPAWN_LOG".to_owned(),
        spawn_log_big.to_string_lossy().into_owned(),
    );
    let big_view = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "bigsrv".to_owned(),
            description: Some("24 tools".to_owned()),
            transport: McpTransportKind::Stdio,
            command: Some("python3".to_owned()),
            args: vec![script_big.to_string_lossy().into_owned()],
            cwd: None,
            env: env_big,
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: Some(McpInstancePolicy::PerRun),
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: None,
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(false),
            pinned_version: None,
            default_tool_approval: Some(McpApprovalPolicy::Auto),
            sampling_policy: None,
        })
        .await?;
    hub.confirm_stdio(McpConfirmStdioParams {
        server_id: big_view.id.clone(),
        confirmed: true,
    })
    .await?;

    let mut env_small = BTreeMap::new();
    env_small.insert(
        "MOCK_SPAWN_LOG".to_owned(),
        spawn_log_small.to_string_lossy().into_owned(),
    );
    let small_view = hub
        .upsert(McpUpsertParams {
            id: None,
            name: "smallsrv".to_owned(),
            description: Some("2 tools".to_owned()),
            transport: McpTransportKind::Stdio,
            command: Some("python3".to_owned()),
            args: vec![script_small.to_string_lossy().into_owned()],
            cwd: None,
            env: env_small,
            secret_env: BTreeMap::new(),
            url: None,
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
            oauth: None,
            oauth_client_secret: None,
            instance_policy: Some(McpInstancePolicy::PerRun),
            direct_mode: Some(false),
            scope: Some(McpCapabilityScope::Global),
            workspace_ids: None,
            harnesses: None,
            enabled: Some(true),
            timeout_ms: None,
            source_kind: None,
            source_harness: None,
            source_path: None,
            stdio_confirmed: Some(false),
            pinned_version: None,
            default_tool_approval: Some(McpApprovalPolicy::Auto),
            sampling_policy: None,
        })
        .await?;
    hub.confirm_stdio(McpConfirmStdioParams {
        server_id: small_view.id.clone(),
        confirmed: true,
    })
    .await?;

    // Warm catalog cache once via `mcp.test` (persists 26 tool definitions into `mcp_tool_schemas`).
    let t_big = hub
        .test_server(McpTestParams {
            server_id: big_view.id.clone(),
            workspace_id: None,
        })
        .await?;
    assert_eq!(t_big.tools.len(), 24);
    let t_small = hub
        .test_server(McpTestParams {
            server_id: small_view.id.clone(),
            workspace_id: None,
        })
        .await?;
    assert_eq!(t_small.tools.len(), 2);

    // Pin 1 tool (`bigsrv_tool_03`) so it is ALWAYS exposed directly even in progressive mode.
    hub.set_tool_policy(McpSetToolPolicyParams {
        server_id: big_view.id.clone(),
        tool_name: "bigsrv_tool_03".to_owned(),
        enabled: Some(true),
        approval: Some(McpApprovalPolicy::Auto),
        pinned: Some(true),
    })
    .await?;

    // Verify default discovery config via RPC (`Auto`, threshold 20).
    let cfg: McpDiscoveryConfig = client.call("mcp.discovery_config_get", &json!({})).await?;
    assert_eq!(cfg.mode, McpToolDiscoveryMode::Auto);
    assert_eq!(cfg.progressive_threshold, 20);

    // Clear spawn logs so we prove ZERO upstream processes spawn during `tools/list` in progressive mode!
    let _ = std::fs::remove_file(&spawn_log_big);
    let _ = std::fs::remove_file(&spawn_log_small);

    // Prepare a Claude run session with `@mcp:smallsrv`.
    let inj_claude = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws.id.clone(),
            workspace_name: "mcp-repo".to_owned(),
            workspace_root: ws_dir.clone(),
            thread_id: "thr_prog_1".to_owned(),
            thread_title: "Progressive Test".to_owned(),
            run_id: "run_prog_1".to_owned(),
            node_id: "n1".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "use @mcp:smallsrv".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(tmp.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;

    let catalog = inj_claude
        .progressive_catalog
        .as_deref()
        .ok_or("missing progressive catalog")?;
    assert!(catalog.contains("bigsrv"), "{catalog}");
    let list_resp = hub
        .handle_bridge_rpc(
            Some(&inj_claude.run_token),
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        )
        .await
        .ok_or("missing tools/list response")?;
    let tool_names: Vec<String> = list_resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or("missing tools array")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();

    assert!(tool_names.iter().any(|n| n == "mcp_search_tools"));
    assert!(tool_names.iter().any(|n| n == "mcp_call_tool"));
    // Pinned tool + `@smallsrv` tools MUST appear directly!
    assert!(tool_names.iter().any(|n| n == "bigsrv__bigsrv_tool_03"));
    assert!(tool_names.iter().any(|n| n == "smallsrv__smallsrv_tool_00"));
    assert!(tool_names.iter().any(|n| n == "smallsrv__smallsrv_tool_01"));
    // Non-pinned `bigsrv` tools MUST NOT flood context!
    assert!(!tool_names.iter().any(|n| n == "bigsrv__bigsrv_tool_17"));
    // ZERO upstream servers spawned for `tools/list` (lazy connect from `mcp_tool_schemas` cache)!
    assert!(
        !spawn_log_big.exists(),
        "bigsrv must NOT spawn during progressive tools/list!"
    );
    assert!(
        !spawn_log_small.exists(),
        "smallsrv must NOT spawn during progressive tools/list!"
    );

    // Subscribe to push events to verify `notifications/tools/list_changed` on `claude` (supports list_changed).
    let mut ev_rx = daemon.state.events_tx.subscribe();
    let search_resp = hub
        .handle_bridge_rpc(
            Some(&inj_claude.run_token),
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "mcp_search_tools",
                    "arguments": { "query": "keyword_17", "limit": 5 }
                }
            }),
        )
        .await
        .ok_or("missing search response")?;
    let search_text = search_resp
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .ok_or("missing search text")?;
    assert!(
        search_text.contains("bigsrv__bigsrv_tool_17"),
        "expected bigsrv_tool_17 in search results: {search_text}"
    );
    assert!(
        !spawn_log_big.exists(),
        "mcp_search_tools must serve from cached catalog without spawning bigsrv!"
    );

    // Verify `notifications/tools/list_changed` was emitted for Claude.
    let mut saw_list_changed = false;
    while let Ok((_, ev)) = ev_rx.try_recv() {
        if let PushEvent::McpBridgeNotification(n) = ev
            && n.run_token == inj_claude.run_token
            && n.notification.get("method").and_then(Value::as_str)
                == Some("notifications/tools/list_changed")
        {
            saw_list_changed = true;
        }
    }
    assert!(
        saw_list_changed,
        "claude (mcp_list_changed=true) must receive notifications/tools/list_changed"
    );

    // Repeat `mcp_search_tools` on `agy` (`mcp_list_changed = false`) -> MUST NOT emit list_changed!
    let inj_agy = hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws.id.clone(),
            workspace_name: "mcp-repo".to_owned(),
            workspace_root: ws_dir.clone(),
            thread_id: "thr_prog_2".to_owned(),
            thread_title: "Progressive Agy".to_owned(),
            run_id: "run_prog_2".to_owned(),
            node_id: "n2".to_owned(),
            agent_id: "agy".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "search".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: daemon.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(tmp.path().to_path_buf()),
            carry_over_grants: None,
        })
        .await;
    let _ = hub
        .handle_bridge_rpc(
            Some(&inj_agy.run_token),
            &json!({
                "jsonrpc": "2.0",
                "id": 20,
                "method": "tools/call",
                "params": { "name": "mcp_search_tools", "arguments": { "query": "keyword_17" } }
            }),
        )
        .await;
    while let Ok((_, ev)) = ev_rx.try_recv() {
        if let PushEvent::McpBridgeNotification(n) = ev
            && n.run_token == inj_agy.run_token
        {
            return Err("agy (mcp_list_changed=false) must NOT receive list_changed".into());
        }
    }

    // Add parameter-level Deny rule on `bigsrv_tool_17` when `target == "forbidden"`, then call via `mcp_call_tool`.
    let _: PolicyRule = client
        .call(
            "policy.upsert",
            &PolicyUpsertParams {
                id: None,
                name: "Deny forbidden target".to_owned(),
                effect: PolicyEffect::Deny,
                scope: PolicyScope::Workspace {
                    workspace_id: ws.id.clone(),
                },
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::McpTool {
                    server_id: big_view.id.clone(),
                    tool_pattern: "bigsrv_tool_17".to_owned(),
                    arg_conditions: vec![ArgCondition {
                        json_path: "target".to_owned(),
                        op: ArgConditionOp::Equals,
                        value: "forbidden".to_owned(),
                    }],
                },
                enabled: true,
                reason: Some("protected target".to_owned()),
            },
        )
        .await?;

    let blocked_call = hub
        .handle_bridge_rpc(
            Some(&inj_claude.run_token),
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "mcp_call_tool",
                    "arguments": {
                        "tool_name": "bigsrv__bigsrv_tool_17",
                        "arguments": { "target": "forbidden" }
                    }
                }
            }),
        )
        .await
        .ok_or("missing blocked mcp_call_tool response")?;
    assert!(
        blocked_call.get("error").is_some(),
        "mcp_call_tool must enforce PolicyEvaluator Deny: {blocked_call}"
    );
    assert!(
        !spawn_log_big.exists(),
        "policy-denied call must fail BEFORE lazily spawning upstream server!"
    );

    // Allowed `mcp_call_tool` lazily connects bigsrv, executes tool, and writes audit log!
    let ok_call = hub
        .handle_bridge_rpc(
            Some(&inj_claude.run_token),
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "mcp_call_tool",
                    "arguments": {
                        "tool_name": "bigsrv__bigsrv_tool_17",
                        "arguments": { "target": "safe" }
                    }
                }
            }),
        )
        .await
        .ok_or("missing ok mcp_call_tool response")?;
    let ok_text = ok_call
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .ok_or("missing ok_call text")?;
    assert!(ok_text.contains("executed:bigsrv_tool_17"));
    assert!(
        spawn_log_big.exists(),
        "allowed mcp_call_tool must lazily spawn bigsrv on first real invocation"
    );

    let audits = hub
        .audit_list(McpAuditListParams {
            server_id: Some(big_view.id.clone()),
            workspace_id: None,
            run_id: Some("run_prog_1".to_owned()),
            limit: Some(10),
        })
        .await?;
    assert!(
        audits.entries.len() >= 2,
        "both denied and allowed mcp_call_tool calls must be audited: {audits:?}"
    );

    // Switch discovery config to `Eager` via RPC -> `tools/list` exposes all 26 upstream tools directly!
    let eager_cfg: McpDiscoveryConfig = client
        .call(
            "mcp.discovery_config_set",
            &McpDiscoveryConfigSetParams {
                config: McpDiscoveryConfig {
                    mode: McpToolDiscoveryMode::Eager,
                    progressive_threshold: 20,
                    ..Default::default()
                },
            },
        )
        .await?;
    assert_eq!(eager_cfg.mode, McpToolDiscoveryMode::Eager);

    let eager_resp = hub
        .handle_bridge_rpc(
            Some(&inj_claude.run_token),
            &json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {}}),
        )
        .await
        .ok_or("missing eager tools/list response")?;
    let eager_names: Vec<String> = eager_resp
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or("missing eager tools")?
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    assert!(eager_names.iter().any(|n| n == "bigsrv__bigsrv_tool_23"));
    assert!(!eager_names.iter().any(|n| n == "mcp_search_tools"));

    hub.release_run_session(&inj_claude.run_token).await;
    hub.release_run_session(&inj_agy.run_token).await;
    daemon.shutdown().await;
    Ok(())
}
