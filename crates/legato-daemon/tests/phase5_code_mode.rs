//! Exercise code mode across the bridge, isolated worker, Inbox and durable effect ledger.
use std::{fs, time::Duration};

use legato_daemon::{DaemonConfig, DaemonHandle, start_server, test_support::RunMcpRegistration};
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionResolveParams, AttentionStatus,
    ExternalSideEffectStatus, IsolationMode, McpApprovalPolicy, McpAuditListParams,
    McpAuditLogEntry, McpDiscoveryConfig, McpSetToolPolicyParams, McpToolDiscoveryMode, NodeKind,
    NodeStatus, PolicyEffect, PolicyOrigin, PolicyScope, PolicyTarget, PolicyUpsertParams,
    PushEvent, RunShape, RunStatus, ToolRiskClass, WorkspaceMode,
};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use tokio::time::timeout;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const LIMIT: Duration = Duration::from_secs(10);
const READ: &str = r#"mcp.call("fixture__read", {})"#;

// The file captures actual dispatches independently of the daemon's audit log.
const UPSTREAM: &str = r#"
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    if 'id' not in req:
        continue
    result = {}
    if req['method'] == 'initialize':
        result = {'protocolVersion':'2025-03-26', 'capabilities':{'tools':{}},
                  'serverInfo':{'name':'fixture', 'version':'1'}}
    elif req['method'] == 'tools/list':
        schema = {'type':'object', 'properties':{'id':{'type':'integer'}}, 'additionalProperties':False}
        result = {'tools':[{'name':n, 'inputSchema':schema} for n in ('read','write')]}
    elif req['method'] == 'tools/call':
        params = req['params']
        name = params['name']
        with open('calls', 'a') as log:
            print(name, file=log)
        if name == 'write' and params['arguments'].get('id') == -1:
            # Acknowledge receipt but deliberately withhold the RPC result.
            print(json.dumps({'jsonrpc':'2.0', 'method':'notifications/message',
                              'params':{'level':'info', 'data':'write received'}}), flush=True)
            continue
        result = {'content':[{'type':'text', 'text':'from upstream'}]}
        if name == 'read' and params['arguments'].get('id') == 123:
            result['structuredContent'] = {'rows': '中' * 96000}
        if name == 'read' and params['arguments'].get('id') == 124:
            result['structuredContent'] = {'token': 'private' * 40000}
        if name == 'write':
            result['structuredContent'] = {'received':params['arguments']}
    print(json.dumps({'jsonrpc':'2.0', 'id':req['id'], 'result':result}), flush=True)
"#;

struct Fixture {
    home: TempDir,
    daemon: DaemonHandle,
    workspace: String,
    run: String,
    node: String,
    server: String,
    token: String,
}

impl Fixture {
    async fn new() -> TestResult<Self> {
        Self::with_servers(&["fixture"]).await
    }

    async fn with_servers(names: &[&str]) -> TestResult<Self> {
        Self::for_harness(names, "claude").await
    }

    async fn for_harness(names: &[&str], agent: &str) -> TestResult<Self> {
        let home = tempdir()?;
        let root = home.path().join("repo");
        fs::create_dir(&root)?;
        let daemon = start_server(DaemonConfig {
            home_dir: home.path().into(),
            socket_path: home.path().join("legatod.sock"),
            db_path: home.path().join("legato.sqlite3"),
            ws_port: None,
            allow_mock_fallback: true,
            live_cli_execution: false,
            mock_chunk_delay: Duration::ZERO,
        })
        .await?;
        if agent.starts_with("acp-") {
            let spec = legato_protocol::CustomAcpHarnessSpec {
                id: agent.into(),
                display_name: "Synthetic ACP".into(),
                binary: home.path().join("unused-acp").display().to_string(),
                args: vec![],
                env: Default::default(),
                default_model: None,
                models: vec![],
                reads_agents_md_natively: false,
                enabled: true,
                created_at: 0,
                updated_at: 0,
            };
            daemon.state.agents.sync_custom_acp_harnesses(&[spec]);
        }
        let store = &daemon.state.store;
        let mode = WorkspaceMode::Engineering;
        let isolation = IsolationMode::WorktreeCow;
        let ws = store.create_workspace("code", &root.to_string_lossy(), mode, isolation)?;
        let thread = store.create_thread(&ws.id, None, "code", mode)?;
        let run = store.create_run(&thread.id, RunShape::Single, isolation, "code", None, None)?;
        let node = store.create_run_node(
            &run.id,
            "agent",
            NodeKind::Agent,
            "code",
            Some(agent),
            None,
            &[],
            None,
        )?;
        store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
        store.update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)?;

        let hub = &daemon.state.mcp_hub;
        let script = home.path().join("fixture.py");
        fs::write(&script, UPSTREAM)?;
        fs::write(home.path().join("calls"), "")?;
        let mut servers = Vec::new();
        for name in names {
            let server = hub
                .upsert(serde_json::from_value(json!({
                    "name":name, "transport":"stdio", "command":"python3", "args":["-I", script],
                    "cwd":home.path(), "stdio_confirmed":true, "enabled":true,
                    "instance_policy":"per_run", "default_tool_approval":"auto"
                }))?)
                .await?;
            servers.push(server.id);
        }
        let session = hub
            .prepare_run_injection(RunMcpRegistration {
                workspace_id: ws.id.clone(),
                workspace_name: ws.name,
                workspace_root: root,
                thread_id: thread.id,
                thread_title: thread.title,
                run_id: run.id.clone(),
                node_id: node.id.clone(),
                agent_id: agent.into(),
                slot_key: None,
                slot_label: None,
                original_input: "code".into(),
                gateway_target_id: None,
                gateway_model: None,
                socket_path: daemon.socket_path.clone(),
                hub_binary_override: None,
                user_home_override: Some(home.path().into()),
                carry_over_grants: None,
            })
            .await;
        Ok(Self {
            home,
            daemon,
            workspace: ws.id,
            run: run.id,
            node: node.id,
            server: servers.into_iter().next().ok_or("no fixture server")?,
            token: session.run_token,
        })
    }

    async fn enable(&self) -> TestResult {
        self.daemon
            .state
            .mcp_hub
            .set_discovery_config(McpDiscoveryConfig {
                code_mode_enabled: true,
                code_mode_workspace_ids: vec![self.workspace.clone()],
                ..Default::default()
            })
            .await?;
        let tools = self.tools().await?;
        for name in ["mcp_execute", "fixture__read", "fixture__write"] {
            assert!(tools.iter().any(|t| t == name), "missing {name}: {tools:?}");
        }
        Ok(())
    }

    async fn rpc(&self, token: Option<&str>, request: Value) -> TestResult<Value> {
        let reply = timeout(
            LIMIT,
            self.daemon.state.mcp_hub.handle_bridge_rpc(token, &request),
        )
        .await?
        .ok_or("missing bridge response")?;
        assert_eq!(reply["id"], request["id"]);
        Ok(reply)
    }

    async fn tools(&self) -> TestResult<Vec<String>> {
        let reply = self.rpc(Some(&self.token), json!({"jsonrpc":"2.0", "id":uuid::Uuid::new_v4().to_string(), "method":"tools/list"})).await?;
        Ok(reply
            .pointer("/result/tools")
            .and_then(Value::as_array)
            .ok_or("missing tools")?
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_owned))
            .collect())
    }

    async fn execute(&self, id: i64, code: &str) -> TestResult<Value> {
        self.rpc(Some(&self.token), execute_request(id, code)).await
    }

    async fn cancel(&self, id: i64) -> TestResult {
        let cancel = json!({"jsonrpc":"2.0", "method":"notifications/cancelled",
            "params":{"requestId":id, "reason":"cancel while waiting"}});
        let reply = self
            .daemon
            .state
            .mcp_hub
            .handle_bridge_rpc(Some(&self.token), &cancel)
            .await;
        assert!(reply.is_none());
        Ok(())
    }

    async fn policy(&self, name: &str, approval: McpApprovalPolicy) -> TestResult {
        self.daemon
            .state
            .mcp_hub
            .set_tool_policy(McpSetToolPolicyParams {
                server_id: self.server.clone(),
                tool_name: name.into(),
                enabled: Some(true),
                approval: Some(approval),
                pinned: None,
            })
            .await?;
        Ok(())
    }

    async fn audits(&self) -> TestResult<Vec<McpAuditLogEntry>> {
        Ok(self
            .daemon
            .state
            .mcp_hub
            .audit_list(McpAuditListParams {
                server_id: Some(self.server.clone()),
                workspace_id: Some(self.workspace.clone()),
                run_id: Some(self.run.clone()),
                limit: None,
            })
            .await?
            .entries)
    }

    fn calls(&self) -> TestResult<String> {
        Ok(fs::read_to_string(self.home.path().join("calls"))?)
    }
}

fn execute_request(id: i64, code: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":"tools/call",
        "params":{"name":"mcp_execute", "arguments":{"code":code}}})
}

fn rejected(reply: Value) {
    assert!(
        reply["error"]["code"].is_number() && reply.get("result").is_none(),
        "{reply}"
    );
}

fn output(reply: Value) -> TestResult<Value> {
    let text = reply
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("expected code mode output, received {reply}"))?;
    Ok(serde_json::from_str(text)?)
}

#[tokio::test]
async fn requires_both_switches_and_a_live_run_attempt() -> TestResult {
    let f = Fixture::new().await?;
    let hub = &f.daemon.state.mcp_hub;
    let default = hub.discovery_config();
    assert!(!default.code_mode_enabled && default.code_mode_workspace_ids.is_empty());
    for (id, enabled, workspace) in [(1, false, f.workspace.as_str()), (2, true, "other")] {
        hub.set_discovery_config(McpDiscoveryConfig {
            code_mode_enabled: enabled,
            code_mode_workspace_ids: vec![workspace.into()],
            ..Default::default()
        })
        .await?;
        assert!(!f.tools().await?.iter().any(|t| t == "mcp_execute"));
        rejected(f.execute(id, READ).await?);
    }
    f.enable().await?;
    rejected(f.rpc(None, execute_request(3, READ)).await?);
    f.daemon.state.store.advance_node_attempt_epoch(&f.node)?;
    rejected(f.execute(4, READ).await?);
    hub.release_run_session(&f.token).await;
    rejected(f.execute(5, READ).await?);
    assert!(f.calls()?.is_empty());
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn progressive_tool_requires_discovery_before_use() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    let hub = &f.daemon.state.mcp_hub;
    hub.set_discovery_config(McpDiscoveryConfig {
        mode: McpToolDiscoveryMode::Progressive,
        ..hub.discovery_config()
    })
    .await?;
    assert!(!f.tools().await?.iter().any(|t| t == "fixture__read"));
    rejected(f.execute(1, READ).await?);
    assert!(f.calls()?.is_empty());
    let search = f
        .rpc(
            Some(&f.token),
            json!({"jsonrpc":"2.0", "id":2, "method":"tools/call",
        "params":{"name":"mcp_search_tools", "arguments":{"query":"read"}}}),
        )
        .await?;
    assert!(
        search["result"].to_string().contains("fixture__read"),
        "{search}"
    );
    assert_eq!(output(f.execute(3, READ).await?)?["value"], "from upstream");
    assert_eq!(f.calls()?, "read\n");
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn calls_require_valid_arguments_and_cannot_cross_servers() -> TestResult {
    let f = Fixture::with_servers(&["fixture", "other"]).await?;
    f.enable().await?;
    assert!(f.tools().await?.iter().any(|t| t == "other__write"));
    rejected(
        f.execute(1, r#"mcp.call("fixture__write", {"id": "bad"})"#)
            .await?,
    );
    assert!(f.calls()?.is_empty());
    let code = r#"before = mcp.call("fixture__read", {})
mcp.call("other__write", {"id": 1})"#;
    rejected(f.execute(2, code).await?);
    assert_eq!(f.calls()?, "read\n");
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn policy_and_quarantine_reject_and_audit_without_dispatch() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    f.policy("write", McpApprovalPolicy::Deny).await?;
    rejected(f.execute(1, r#"mcp.call("fixture__write", {})"#).await?);
    let changed = f.daemon.state.store.record_mcp_tool_schema(
        &f.server,
        "read",
        "changed",
        ToolRiskClass::Read,
    )?;
    assert!(changed.quarantined);
    rejected(f.execute(2, READ).await?);
    assert!(f.calls()?.is_empty());
    let audits = f.audits().await?;
    for (tool, outcome) in [
        ("write", "denied_by_policy"),
        ("read", "denied_quarantined"),
    ] {
        assert!(
            audits.iter().any(|a| a.tool_name == tool
                && a.approval_outcome == outcome
                && a.is_error
                && a.idempotency_key.is_none()),
            "{audits:?}"
        );
    }
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn two_identical_writes_have_distinct_effects_and_cannot_be_replayed() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    let code = r#"first = mcp.call("fixture__write", {"id": 7})
second = mcp.call("fixture__write", {"id": 7})
print("done")
first["received"]["id"] + second["received"]["id"]"#;
    let result = output(f.execute(1, code).await?)?;
    assert_eq!(result["value"], 14);
    assert_eq!(result["stdout"], "done\n");
    assert_eq!(result["stdout_bytes"], 5);
    assert_eq!(result["truncated"], false);
    let audits = f.audits().await?;
    assert_eq!(audits.len(), 2, "{audits:?}");
    assert_ne!(audits[0].idempotency_key, audits[1].idempotency_key);
    for audit in audits {
        assert_eq!(audit.tool_name, "write");
        assert!(!audit.is_error);
        let key = audit.idempotency_key.ok_or("missing write reservation")?;
        let effect = f.daemon.state.store.external_side_effect(&key)?;
        assert_eq!(effect.status, ExternalSideEffectStatus::Completed);
        assert_eq!(effect.run_id.as_ref(), Some(&f.run));
        assert_eq!(effect.node_id.as_ref(), Some(&f.node));
        assert_eq!(effect.attempt_epoch, 1);
    }
    rejected(f.execute(1, code).await?);
    assert_eq!(f.calls()?, "write\nwrite\n");
    f.daemon.shutdown().await;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhileWaiting {
    Approve,
    Similar,
    Deny,
    Cancel,
    Upgrade,
    RetryNode,
    RevokeWorkspace,
    ChangePolicy(PolicyEffect),
    ChangeSchema,
}

async fn exercise_approval(f: &Fixture, id: i64, action: WhileWaiting) -> TestResult {
    let state = &f.daemon.state;
    let mut events = state.events_tx.subscribe();
    let code = r#"before = 41
r = mcp.call("fixture__write", {"id": before})
r["received"]["id"] + 1"#;
    let calls_before = f.calls()?;
    let pending = f.execute(id, code);
    tokio::pin!(pending);
    let item = loop {
        tokio::select! {
            result = &mut pending => return Err(format!("finished before approval: {result:?}").into()),
            event = events.recv() => {
                if let (_, PushEvent::AttentionChanged(item)) = event?
                    && item.kind == AttentionKind::McpToolApproval
                    && item.status == AttentionStatus::Pending {
                    break item;
                }
            }
        }
    };
    assert_eq!(f.calls()?, calls_before);
    assert_eq!(item.run_id.as_ref(), Some(&f.run));
    assert_eq!(item.node_id.as_ref(), Some(&f.node));
    let evidence: Value = serde_json::from_str(&item.evidence_json)?;
    assert_eq!(evidence["tool_name"], "fixture__write");
    assert_eq!(evidence["arguments"], json!({"id":41}));
    assert!(evidence["code_execution"].is_string());
    assert_eq!(evidence["code_ordinal"], 1);

    match action {
        WhileWaiting::Approve | WhileWaiting::Deny | WhileWaiting::Similar => {}
        WhileWaiting::Cancel | WhileWaiting::Upgrade => {
            if action == WhileWaiting::Upgrade {
                let client = legato_client::DaemonClient::connect(&f.daemon.socket_path).await?;
                let result = timeout(LIMIT, client.shutdown_for_upgrade(None, Some(0))).await??;
                assert!(result.accepted);
            } else {
                f.cancel(id).await?;
            }
            rejected(pending.await?);
            assert_eq!(
                state.attention.get(&item.id)?.status,
                AttentionStatus::Expired
            );
            assert!(f.audits().await?.iter().any(|audit| {
                audit.attention_item_id.as_ref() == Some(&item.id)
                    && audit.is_error
                    && audit.approval_outcome == "approval_expired"
                    && audit.idempotency_key.is_none()
            }));
            assert_eq!(f.calls()?, calls_before);
            return Ok(());
        }
        WhileWaiting::RetryNode => {
            state.store.advance_node_attempt_epoch(&f.node)?;
        }
        WhileWaiting::RevokeWorkspace => {
            state
                .mcp_hub
                .set_discovery_config(McpDiscoveryConfig {
                    code_mode_workspace_ids: Vec::new(),
                    ..state.mcp_hub.discovery_config()
                })
                .await?;
            rejected(pending.await?);
            assert_eq!(
                state.attention.get(&item.id)?.status,
                AttentionStatus::Expired
            );
            assert!(f.audits().await?.iter().any(|audit| {
                audit.attention_item_id.as_ref() == Some(&item.id)
                    && audit.is_error
                    && audit.approval_outcome == "approval_expired"
                    && audit.idempotency_key.is_none()
            }));
            assert_eq!(f.calls()?, calls_before);
            return Ok(());
        }
        WhileWaiting::ChangePolicy(effect) => {
            state.store.upsert_policy_rule(&PolicyUpsertParams {
                id: None,
                name: "New write rule".into(),
                effect,
                scope: PolicyScope::Workspace {
                    workspace_id: f.workspace.clone(),
                },
                origin: PolicyOrigin::UserConfigured,
                target: PolicyTarget::McpTool {
                    server_id: f.server.clone(),
                    tool_pattern: "write".into(),
                    arg_conditions: vec![],
                },
                enabled: true,
                reason: None,
            })?;
        }
        WhileWaiting::ChangeSchema => {
            let changed = state.store.record_mcp_tool_schema(
                &f.server,
                "write",
                "changed",
                ToolRiskClass::Write,
            )?;
            assert!(changed.quarantined);
        }
    }
    let approve = state.attention.resolve(
        AttentionResolveParams {
            item_id: item.id.clone(),
            expected_version: item.version,
            action: if action == WhileWaiting::Deny {
                AttentionDecisionAction::Deny
            } else if action == WhileWaiting::Similar {
                AttentionDecisionAction::AllowSimilar
            } else {
                AttentionDecisionAction::Allow
            },
            selected_option_ids: vec![],
            answer_text: None,
            note: None,
            chosen_node_id: None,
            decided_by: Some("user".into()),
            command_override: None,
            exit_plan_action: None,
            client_request_id: format!("allow-once-{id}"),
        },
        None,
    );
    let (reply, decision) = timeout(LIMIT, async { tokio::join!(pending, approve) }).await?;
    decision?;
    let audit = f
        .audits()
        .await?
        .into_iter()
        .find(|a| a.attention_item_id.as_ref() == Some(&item.id))
        .ok_or_else(|| format!("missing approval audit for {action:?}"))?;
    if matches!(action, WhileWaiting::Approve | WhileWaiting::Similar) {
        assert_eq!(output(reply?)?["value"], 42);
        assert_eq!(
            audit.approval_outcome,
            if action == WhileWaiting::Similar {
                "approved_similar"
            } else {
                "approved_once"
            }
        );
        assert_eq!(f.calls()?, format!("{calls_before}write\n"));
    } else {
        rejected(reply?);
        assert!(
            audit.is_error && audit.idempotency_key.is_none(),
            "{action:?}: {audit:?}"
        );
        assert_eq!(f.calls()?, calls_before, "{action:?}");
    }
    Ok(())
}

#[tokio::test]
async fn approval_resumes_only_live_requests_and_cancellation_expires_the_waiter() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    f.policy("write", McpApprovalPolicy::Ask).await?;
    exercise_approval(&f, 1, WhileWaiting::Approve).await?;
    exercise_approval(&f, 4, WhileWaiting::Deny).await?;
    exercise_approval(&f, 2, WhileWaiting::Cancel).await?;
    exercise_approval(&f, 3, WhileWaiting::RetryNode).await?;
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn upgrade_drains_an_inbox_wait_and_blocks_new_code() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    f.policy("write", McpApprovalPolicy::Ask).await?;
    exercise_approval(&f, 1, WhileWaiting::Upgrade).await?;
    rejected(f.execute(2, READ).await?);
    assert!(f.calls()?.is_empty());
    timeout(LIMIT, f.daemon.shutdown()).await?;
    Ok(())
}

#[tokio::test]
async fn approval_cannot_override_workspace_revocation_policy_changes_or_schema_drift() -> TestResult
{
    for change in [
        WhileWaiting::RevokeWorkspace,
        WhileWaiting::ChangePolicy(PolicyEffect::Deny),
        WhileWaiting::ChangePolicy(PolicyEffect::Ask),
        WhileWaiting::ChangeSchema,
    ] {
        let f = Fixture::new().await?;
        f.enable().await?;
        f.policy("write", McpApprovalPolicy::Ask).await?;
        exercise_approval(&f, 1, change).await?;
        f.daemon.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn cancellation_after_dispatch_records_unknown_and_blocks_replay() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    let mut events = f.daemon.state.events_tx.subscribe();
    let code = r#"mcp.call("fixture__write", {"id": -1})"#;
    {
        let pending = f.execute(1, code);
        tokio::pin!(pending);
        loop {
            tokio::select! {
                reply = &mut pending => return Err(format!("finished before receipt: {reply:?}").into()),
                event = events.recv() => {
                    if let (_, PushEvent::McpBridgeNotification(msg)) = event?
                        && msg.run_token == f.token
                        && msg.notification["method"] == "notifications/message"
                        && msg.notification["params"]["data"] == "write received" {
                        break;
                    }
                }
            }
        }
        assert_eq!(f.calls()?, "write\n");
        f.cancel(1).await?;
        rejected(pending.await?);
    }
    let audits = f.audits().await?;
    assert_eq!(audits.len(), 1, "{audits:?}");
    assert!(audits[0].is_error);
    let key = audits[0]
        .idempotency_key
        .as_deref()
        .ok_or("missing dispatched write")?;
    let effect = f.daemon.state.store.external_side_effect(key)?;
    assert_eq!(effect.status, ExternalSideEffectStatus::Unknown);
    rejected(f.execute(1, code).await?);
    assert_eq!(f.calls()?, "write\n");
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn pages_are_execution_local_and_sensitive_results_are_not_retained() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    let script = r#"ref = mcp.call('fixture__read', {'id': 123})
first = mcp.read(ref['artifact'], 0)
second = mcp.read(ref['artifact'], first['next_offset'])
[ref['artifact'], first['complete'], second['next_offset'], second['text'][0]]"#;
    let result = output(f.execute(1, script).await?)?;
    let row = &result["value"];
    assert_eq!(row[1], false);
    assert!(row[2].as_u64().is_some_and(|n| n > 130000));
    assert_eq!(row[3], "中");
    rejected(f.execute(2, &format!("mcp.read({}, 0)", row[0])).await?);
    let sensitive = f
        .execute(3, "mcp.call('fixture__read', {'id': 124})")
        .await?;
    assert!(!sensitive.to_string().contains("private"));
    rejected(sensitive);
    assert_eq!(f.calls()?, "read\nread\n");
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn escaped_output_is_bounded_and_failed_workers_leave_the_run_usable() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    for (i, script) in [
        "while True: pass",
        "'a' * 100000000",
        "open('test')",
        "mcp.call('mcp_execute', {})",
        "print('x' * 65536)",
        "{'password': 'x' * 20000}",
    ]
    .iter()
    .enumerate()
    {
        rejected(f.execute(i as i64, script).await?);
    }
    let reply = f
        .execute(
            20,
            r#"print('中' * 4000)
{'data': '"' * 8100}"#,
        )
        .await?;
    assert!(reply["result"].to_string().len() <= 32768);
    let response = output(reply)?;
    assert_eq!(response["truncated"], true);
    assert_eq!(response["stdout_bytes"], 12001);
    assert!(response["stdout"].as_str().is_some_and(|s| s.len() <= 8192));
    assert_eq!(response["value"]["data"], "\"".repeat(8100));
    let small = output(f.execute(22, "print('\\x01' * 8192)\n42").await?)?;
    assert_eq!(small["value"], 42);
    assert_eq!(small["truncated"], true);
    assert!(output(f.execute(23, "'x' * 17000").await?)?["value"]["artifact"].is_string());
    assert_eq!(output(f.execute(21, "40+2").await?)?["value"], 42);
    assert!(f.calls()?.is_empty());
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn code_mode_toggle_preserves_direct_calls_across_builtin_and_custom_harnesses() -> TestResult
{
    for agent in [
        "claude",
        "codex",
        "agy",
        "opencode",
        "kimi",
        "dsh",
        "pi",
        "acp-fixture",
    ] {
        let f = Fixture::for_harness(&["fixture"], agent).await?;
        let state = &f.daemon.state;
        let info = state
            .agents
            .info_for(agent)
            .ok_or_else(|| format!("unregistered harness {agent}"))?;
        let baseline = f.tools().await?;
        assert!(baseline.iter().any(|t| t == "fixture__read"), "{agent}");
        assert!(!baseline.iter().any(|t| t == "mcp_execute"), "{agent}");

        for enabled in [true, false] {
            let mut events = state.events_tx.subscribe();
            state
                .mcp_hub
                .set_discovery_config(McpDiscoveryConfig {
                    code_mode_enabled: enabled,
                    code_mode_workspace_ids: vec![f.workspace.clone()],
                    ..Default::default()
                })
                .await?;
            // The Hub publishes configuration changes before the setter returns.
            let mut notifications = 0;
            while let Ok((_, event)) = events.try_recv() {
                if let PushEvent::McpBridgeNotification(msg) = event
                    && msg.notification["method"] == "notifications/tools/list_changed"
                {
                    assert_eq!(msg.run_token, f.token, "{agent}");
                    notifications += 1;
                }
            }
            assert_eq!(
                notifications,
                usize::from(info.capabilities.mcp_list_changed),
                "{agent} enabled={enabled}"
            );
            let tools = f.tools().await?;
            assert_eq!(tools.iter().any(|t| t == "mcp_execute"), enabled, "{agent}");
            assert!(tools.iter().any(|t| t == "fixture__read"), "{agent}");
            if enabled {
                let result = output(f.execute(1, READ).await?)?;
                assert_eq!(result["value"], "from upstream", "{agent}");
            } else {
                rejected(f.execute(2, READ).await?);
                let direct = json!({"jsonrpc":"2.0", "id":3, "method":"tools/call",
                    "params":{"name":"fixture__read", "arguments":{}}});
                let reply = f.rpc(Some(&f.token), direct).await?;
                assert_eq!(
                    reply["result"]["content"][0]["text"], "from upstream",
                    "{agent}"
                );
            }
        }
        assert_eq!(f.calls()?, "read\nread\n", "{agent}");
        let audits = f.audits().await?;
        assert_eq!(audits.len(), 2, "{agent}: {audits:?}");
        assert!(
            audits
                .iter()
                .all(|a| a.agent_id.as_deref() == Some(agent) && !a.is_error)
        );
        f.daemon.shutdown().await;
    }
    Ok(())
}

#[tokio::test]
async fn relay_eof_abandons_approval_and_reaps_worker() -> TestResult {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let f = Fixture::new().await?;
    f.enable().await?;
    f.policy("write", McpApprovalPolicy::Ask).await?;
    let mut events = f.daemon.state.events_tx.subscribe();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_legatod"))
        .arg("mcp")
        .arg("--socket")
        .arg(&f.daemon.socket_path)
        .arg("--run")
        .arg(&f.token)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("missing pipe")?;
    let req = execute_request(91, "mcp.call('fixture__write', {})");
    stdin.write_all(format!("{req}\n").as_bytes()).await?;
    let mut item_id = None;
    timeout(LIMIT, async {
        while let Ok((_, event)) = events.recv().await {
            if let PushEvent::AttentionChanged(item) = event
                && item.kind == AttentionKind::McpToolApproval
                && item.status == AttentionStatus::Pending
            {
                item_id = Some(item.id);
                stdin.shutdown().await?;
                drop(stdin);
                break;
            }
        }
        assert!(child.wait().await?.success());
        while let Ok((_, event)) = events.recv().await {
            if let PushEvent::AttentionChanged(item) = event
                && Some(&item.id) == item_id.as_ref()
                && item.status == AttentionStatus::Expired
            {
                return Ok::<_, Box<dyn std::error::Error>>(());
            }
        }
        Err("missing expired approval".into())
    })
    .await??;
    assert!(f.calls()?.is_empty());
    timeout(LIMIT, f.daemon.shutdown()).await?;
    Ok(())
}

/// Measure the entire local bridge call, including admission, a fresh process,
/// first useful response, reaping and durable completion. Run with --release.
#[tokio::test]
#[ignore = "opt-in release timing on an idle machine"]
async fn worker_startup_samples() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    for id in 0..5 {
        let start = std::time::Instant::now();
        let reply = f.execute(id, "40 + 2").await?;
        let elapsed = start.elapsed().as_micros();
        assert_eq!(output(reply)?["value"], 42);
        println!("worker_us {id} {elapsed}");
    }
    f.daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn similar_approval_applies_to_this_tool_and_reuses_the_session_rule() -> TestResult {
    let f = Fixture::new().await?;
    f.enable().await?;
    f.policy("write", McpApprovalPolicy::Ask).await?;
    exercise_approval(&f, 1, WhileWaiting::Similar).await?;
    output(
        f.execute(2, "mcp.call('fixture__write', {'id': 42})")
            .await?,
    )?;
    assert_eq!(f.calls()?, "write\nwrite\n");
    assert!(
        f.audits()
            .await?
            .iter()
            .any(|a| a.approval_outcome == "approved_similar_cached")
    );
    f.daemon.shutdown().await;
    Ok(())
}
