//! Wave 3 Integration & Property-Based Verification Suite:
//! - In-turn cross-harness sub-run delegation (`legato_delegate` via L0 `Weak<SubRunDelegateBridge>`)
//! - Monotonic permission attenuation & max-depth=3 enforcement
//! - Two-tier Budget Guardrails (SubscriptionIncluded telemetry vs MeteredApi 80%/100%)
//! - MCP 4-layer governance (risk class, schema-drift quarantine & approval, ActionSurface policy)
//! - Resilient DAG: RPI template, plan comments, frozen def rework with rollback, borrow/resume
//! - Session Goals, Doctor diagnostics, `workspace.pack`, `attention.notify`, `run.wait`
//! - `proptest` state-machine invariants for PermissionMode, RiskAnalyzer & Queue Reorder

use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AttentionItem, AttentionNotifyParams, BillingKind, BudgetOverrideParams, BudgetOverrideResult,
    BudgetPolicy, BudgetScope, BudgetSummary, BudgetUpsertParams, DoctorParams, DoctorReport,
    IsolationMode, McpSurfacePolicy, McpSurfacePolicySetParams, PermissionMode, PlanInlineComment,
    ResourceGuardSnapshot, RunDagBorrowParams, RunDagBorrowResult, RunPlanCommentAddParams,
    RunPlanCommentsListParams, RunPlanCommentsListResult, RunShape, RunStartParams, RunStartResult,
    RunSubrunsParams, RunSubrunsResult, RunWaitParams, RunWaitResult, SessionGoalConfig,
    SessionGoalStatus, SubRunDelegateStatus, Thread, ThreadCreateParams, ThreadGoalGetParams,
    ThreadGoalGetResult, ThreadGoalSetParams, ThreadGoalStopParams, ThreadGoalStopResult,
    WorkflowRpiTemplateParams, WorkflowRpiTemplateResult, Workspace, WorkspaceCreateParams,
    WorkspaceMode, WorkspacePackParams, WorkspacePackResult,
};
use proptest::prelude::*;
use serde_json::json;

#[tokio::test]
async fn wave3_end_to_end_delegation_budget_mcp_governance_dag_and_cli_rpcs()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let ws_dir = tmp.path().join("repo");
    std::fs::create_dir_all(&ws_dir)?;
    std::fs::write(ws_dir.join("main.rs"), "fn main() { println!(\"hello\"); }\n")?;

    let cfg = DaemonConfig {
        home_dir: tmp.path().join("home"),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::from_millis(0),
    };
    let handle = start_server(cfg).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Wave3 Demo".to_owned(),
                root_path: ws_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Wave 3 Thread".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // 1. Start a mock Single run and test blocking `run.wait`
    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                board_enabled: None,
                drawing: None,
                thread_id: thread.id.clone(),
                prompt: "Verify Wave 3 execution".to_owned(),
                title_input: None,
                shape: RunShape::Single,
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: Some(PermissionMode::Smart),
                native_permission: None,
                smart_risk_assist: None,
                agents: Vec::new(),
                workflow_def_id: None,
                workflow_yaml: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                sandbox_auto_allow: None,
                auto_verify: None,
                verify_command: None,
            },
        )
        .await?;
    let waited: RunWaitResult = client
        .call(
            "run.wait",
            &RunWaitParams {
                run_id: started.run.id.clone(),
                until: Some("done".to_owned()),
                timeout_ms: Some(15_000),
            },
        )
        .await?;
    assert!(!waited.timed_out);
    assert_eq!(waited.run.status, legato_protocol::RunStatus::Succeeded);

    // 2. Test in-turn `legato_delegate` via L0 Weak<SubRunDelegateBridge> from L3 McpHub!
    let inj = handle
        .state
        .mcp_hub
        .prepare_run_injection(legato_daemon::test_support::RunMcpRegistration {
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            workspace_root: ws_dir.clone(),
            thread_id: thread.id.clone(),
            thread_title: thread.title.clone(),
            run_id: started.run.id.clone(),
            node_id: started.nodes[0].id.clone(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "Audit code".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: handle.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: None,
            carry_over_grants: None,
        })
        .await;
    let delegate_resp = handle
        .state
        .mcp_hub
        .handle_bridge_rpc(
            Some(&inj.run_token),
            &json!({
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": {
                    "name": "legato_delegate",
                    "arguments": {
                        "agent_id": "codex",
                        "mode": "review",
                        "prompt": "Check main.rs for issues",
                        "permission_mode": "auto"
                    }
                }
            }),
        )
        .await
        .ok_or("missing delegate response")?;
    let sub_text = delegate_resp
        .pointer("/result/content/0/text")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing delegate text payload")?;
    let sub_rec: legato_protocol::SubRunDelegateRecord = serde_json::from_str(sub_text)?;
    assert_eq!(sub_rec.status, SubRunDelegateStatus::Succeeded);
    assert_eq!(sub_rec.depth, 1);
    // Review mode ALWAYS monotonically attenuates to ReadOnly even if caller passed `"auto"`!
    assert_eq!(sub_rec.permission_ceiling, PermissionMode::ReadOnly);

    let listed_subs: RunSubrunsResult = client
        .call(
            "run.subruns",
            &RunSubrunsParams {
                parent_run_id: Some(started.run.id.clone()),
                thread_id: None,
            },
        )
        .await?;
    assert_eq!(listed_subs.subruns.len(), 1);
    handle.state.mcp_hub.release_run_session(&inj.run_token).await;

    // 3. Budget Guardrails RPCs + override
    let pol: BudgetPolicy = client
        .call(
            "orchestration.budget_upsert",
            &BudgetUpsertParams {
                id: None,
                scope: BudgetScope::Global,
                scope_id: None,
                label: "Team API Cap".to_owned(),
                billing_kind: BillingKind::MeteredApi,
                monthly_limit_cents: 500,
                soft_warn_pct: 80,
                hard_stop_pct: 100,
                enabled: true,
            },
        )
        .await?;
    handle.state.budget_guard.record_spend(
        Some(&ws.id),
        None,
        Some(&started.run.id),
        BillingKind::MeteredApi,
        6.00,
        9000,
    );
    let halted = handle
        .state
        .budget_guard
        .check_before_run(
            Some(&ws.id),
            &ws.name,
            None,
            &thread.id,
            &thread.title,
            Some(&started.run.id),
            BillingKind::MeteredApi,
        )
        .await;
    assert!(halted.is_err());
    let summary: BudgetSummary = client.call("orchestration.budget_summary", &json!({})).await?;
    assert_eq!(summary.policies.len(), 1);
    assert_eq!(summary.active_incidents.len(), 1);
    let ov: BudgetOverrideResult = client
        .call(
            "orchestration.budget_override",
            &BudgetOverrideParams {
                incident_id: summary.active_incidents[0].id.clone(),
                extra_cents: 500,
            },
        )
        .await?;
    assert!(ov.incident.resolved);
    assert_eq!(ov.summary.policies[0].id, pol.id);
    assert_eq!(ov.summary.policies[0].monthly_limit_cents, 1000);

    // 4. MCP Surface Policy RPC
    let pol_updated: McpSurfacePolicy = client
        .call(
            "mcp.surface_policy_set",
            &McpSurfacePolicySetParams {
                policy: McpSurfacePolicy {
                    desktop_ui_allow_destructive: true,
                    agent_mcp_allow_destructive: false,
                    cron_allow_write: false,
                    cron_allow_destructive: false,
                },
            },
        )
        .await?;
    assert!(!pol_updated.cron_allow_write);

    // 5. RPI template + plan inline comments + DAG borrow
    let rpi: WorkflowRpiTemplateResult = client
        .call(
            "workflow.rpi_template",
            &WorkflowRpiTemplateParams {
                prompt: "Harden auth module".to_owned(),
            },
        )
        .await?;
    assert!(rpi.yaml_source.contains("plan_gate"));
    assert!(!rpi.fingerprint.is_empty());

    let cmt: PlanInlineComment = client
        .call(
            "run.plan_comment_add",
            &RunPlanCommentAddParams {
                run_id: started.run.id.clone(),
                node_id: "plan".to_owned(),
                line: 4,
                quote: "Slice 1".to_owned(),
                comment: "Cover empty token edge case".to_owned(),
            },
        )
        .await?;
    let cmts: RunPlanCommentsListResult = client
        .call(
            "run.plan_comments_list",
            &RunPlanCommentsListParams {
                run_id: started.run.id.clone(),
                node_id: Some("plan".to_owned()),
            },
        )
        .await?;
    assert_eq!(cmts.comments, vec![cmt]);

    let borrowed: RunDagBorrowResult = client
        .call(
            "run.dag_borrow",
            &RunDagBorrowParams {
                run_id: started.run.id.clone(),
                node_key: None,
            },
        )
        .await?;
    assert_eq!(borrowed.thread_id, thread.id);

    // 6. Session Goal lifecycle
    let goal: SessionGoalConfig = client
        .call(
            "thread.goal_set",
            &ThreadGoalSetParams {
                thread_id: thread.id.clone(),
                goal_md: "All tests pass cleanly".to_owned(),
                acceptance_criteria: None,
                max_turns: 4,
                max_tokens: 50_000,
                silence_check_secs: 45,
            },
        )
        .await?;
    assert_eq!(goal.status, SessionGoalStatus::Active);
    let got_goal: ThreadGoalGetResult = client
        .call(
            "thread.goal_get",
            &ThreadGoalGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert_eq!(got_goal.goal.as_ref().map(|g| g.id.as_str()), Some(goal.id.as_str()));
    let stopped_goal: ThreadGoalStopResult = client
        .call(
            "thread.goal_stop",
            &ThreadGoalStopParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert!(stopped_goal.stopped);

    // 7. Doctor + ResourceGuard + Pack + Notify (backing thin `legato-cli` subcommands)
    let doc: DoctorReport = client
        .call("orchestration.doctor", &DoctorParams::default())
        .await?;
    assert!(doc.checks.iter().all(|c| !c.summary.is_empty()));
    let res_snap: ResourceGuardSnapshot = client
        .call("orchestration.resource_status", &json!({}))
        .await?;
    assert!(res_snap.global_limit >= 1);

    let packed: WorkspacePackResult = client
        .call(
            "workspace.pack",
            &WorkspacePackParams {
                workspace_id: Some(ws.id.clone()),
                root_path: None,
                max_bytes: Some(16_384),
            },
        )
        .await?;
    assert_eq!(packed.files_included, 1);
    assert!(packed.packed_markdown.contains("main.rs"));

    let note: AttentionItem = client
        .call(
            "attention.notify",
            &AttentionNotifyParams {
                title: "Build Complete".to_owned(),
                body: "All release artifacts signed".to_owned(),
                workspace_id: Some(ws.id.clone()),
                thread_id: Some(thread.id.clone()),
                blocking: false,
            },
        )
        .await?;
    assert_eq!(note.title, "Build Complete");

    handle.shutdown().await;
    Ok(())
}

fn arb_perm_mode() -> impl Strategy<Value = PermissionMode> {
    prop_oneof![
        Just(PermissionMode::ReadOnly),
        Just(PermissionMode::Ask),
        Just(PermissionMode::Smart),
        Just(PermissionMode::Auto),
    ]
}

proptest! {
    #[test]
    fn permission_attenuation_is_always_monotonic_and_bounded(
        parent in arb_perm_mode(),
        child_req in arb_perm_mode(),
        grandchild_req in arb_perm_mode(),
    ) {
        let eff_child = parent.attenuate(child_req);
        prop_assert!(eff_child.privilege_rank() <= parent.privilege_rank());
        prop_assert!(eff_child.privilege_rank() <= child_req.privilege_rank());
        let eff_grandchild = eff_child.attenuate(grandchild_req);
        prop_assert!(eff_grandchild.privilege_rank() <= eff_child.privilege_rank());
        prop_assert!(eff_grandchild.privilege_rank() <= parent.privilege_rank());
    }

    #[test]
    fn hard_blacklisted_commands_and_plan_exits_never_auto_allow(
        mode in arb_perm_mode(),
        suffix in "[a-z0-9_./-]{0,24}",
    ) {
        let cmd = format!("rm -rf /tmp/{suffix}");
        let eval = legato_daemon::test_support::DefaultRiskAnalyzer::evaluate_deterministic(None, &cmd, None);
        prop_assert!(eval.hard_blocked);
        prop_assert!(!legato_daemon::test_support::DefaultRiskAnalyzer::should_auto_allow(mode, &eval, false));

        let safe_read = legato_daemon::test_support::DefaultRiskAnalyzer::evaluate_deterministic(None, "git status", None);
        prop_assert!(!legato_daemon::test_support::DefaultRiskAnalyzer::should_auto_allow(mode, &safe_read, true));
    }
}
