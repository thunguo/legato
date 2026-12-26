use std::os::unix::fs::PermissionsExt;

use legato_db::Store;
use legato_gateway::{ProviderRecord, ProviderVault, WireProtocol};
use legato_protocol::AgentBinding;
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionResolveParams, AttentionStatus, IsolationMode,
    NoteDeliveryMode, PermissionMode, PushEvent, RunShape, WorkspaceMode,
};
use tempfile::tempdir;
use tokio::sync::{broadcast, mpsc, watch};

use std::sync::Arc;

use super::*;
use crate::execution::types::{AdapterRunRequest, CliDialect};
use crate::infra::AttentionBus;
use crate::infra::EventPublisher;

struct TestBridgeHarness {
    store: Store,
    attention: Arc<AttentionBus>,
    events_tx: broadcast::Sender<(u64, PushEvent)>,
    ws_id: String,
    thread_id: String,
    run_id: String,
    node_id: String,
    cwd: PathBuf,
    _dir: tempfile::TempDir,
}

impl TestBridgeHarness {
    fn new(agent_id: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = tempdir()?;
        let cwd = dir.path().join("workspace");
        std::fs::create_dir_all(&cwd)?;
        let store = Store::open(dir.path().join("test.sqlite3"))?;
        let ws = store.create_workspace(
            "BridgeWS",
            &cwd.display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::DirectSnapshot,
        )?;
        let thread = store.create_thread(
            &ws.id,
            None,
            "Bridge Test Thread",
            WorkspaceMode::Engineering,
        )?;
        let run = store.create_run(
            &thread.id,
            RunShape::Single,
            IsolationMode::DirectSnapshot,
            "Write file with permission",
            Some(agent_id),
            None,
        )?;
        let node = store.create_run_node(
            &run.id,
            "answer",
            legato_protocol::NodeKind::Agent,
            agent_id,
            Some(agent_id),
            None,
            &[],
            Some("Write file"),
        )?;
        let (events_tx, _) = broadcast::channel(256);
        let publisher = EventPublisher::new(store.clone(), events_tx.clone());
        let attention = Arc::new(AttentionBus::new(store.clone(), publisher));
        Ok(Self {
            store,
            attention,
            events_tx,
            ws_id: ws.id,
            thread_id: thread.id,
            run_id: run.id,
            node_id: node.id,
            cwd,
            _dir: dir,
        })
    }

    fn ctx(
        &self,
        agent_id: &str,
        perm: PermissionMode,
    ) -> (BridgeAttentionContext, watch::Sender<bool>) {
        let (cancel_tx, cancel_rx) = watch::channel(false);
        (
            BridgeAttentionContext {
                native_session_epoch: None,
                run_epoch: None,
                attempt_count: None,
                attention: Arc::clone(&self.attention),
                workspace_id: self.ws_id.clone(),
                workspace_name: "BridgeWS".to_owned(),
                thread_id: self.thread_id.clone(),
                thread_title: "Bridge Test Thread".to_owned(),
                run_id: self.run_id.clone(),
                node_id: self.node_id.clone(),
                agent_id: agent_id.to_owned(),
                slot_key: Some(format!("{agent_id}::native_official")),
                slot_label: Some(agent_id.to_owned()),
                original_input: "Write file with permission".to_owned(),
                permission_mode: perm,
                native_permission: None,
                permission_risk_tier: perm.to_risk_tier(),
                smart_risk_assist: perm == PermissionMode::Smart,
                cancel_rx,
                steer_rx: None,
                compacting: None,
                custom_acp_spec: None,
            },
            cancel_tx,
        )
    }

    fn write_mock_script(&self, name: &str, body: &str) -> Result<PathBuf, std::io::Error> {
        let path = self._dir.path().join(name);
        std::fs::write(&path, body)?;
        let mut perms = std::fs::metadata(&path)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms)?;
        Ok(path)
    }
}

async fn resolve_next_attention(
    mut rx: broadcast::Receiver<(u64, PushEvent)>,
    attention: Arc<AttentionBus>,
    expected_kind: AttentionKind,
    action: AttentionDecisionAction,
    answer_text: Option<String>,
    note: Option<String>,
) -> Result<legato_protocol::AttentionResolveResult, Box<dyn std::error::Error + Send + Sync>> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(25);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_, PushEvent::AttentionChanged(item)))) =
            tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await
            && item.kind == expected_kind
            && item.status == AttentionStatus::Pending
        {
            let res = attention
                .resolve(
                    AttentionResolveParams {
                        item_id: item.id,
                        expected_version: item.version,
                        client_request_id: format!("bridge_test_{}", Uuid::new_v4().simple()),
                        action,
                        selected_option_ids: Vec::new(),
                        answer_text,
                        note,
                        chosen_node_id: None,
                        decided_by: None,
                        command_override: None,
                        exit_plan_action: None,
                    },
                    None,
                )
                .await
                .map_err(|e| e.detail)?;
            return Ok(res);
        }
    }
    Err("timed out waiting for expected pending AttentionItem".into())
}

#[tokio::test]
async fn claude_bridge_handles_permission_allow_deny_question_and_cancel()
-> Result<(), Box<dyn std::error::Error>> {
    let h = TestBridgeHarness::new("claude")?;
    let mock = h.write_mock_script(
            "mock_claude.py",
            r#"#!/usr/bin/env python3
import json, os, sys

mode = os.environ.get("MOCK_MODE", "perm")
line = sys.stdin.readline()
_ = json.loads(line)
print(json.dumps({"type":"system","subtype":"init","session_id":"claude_sid_42"}), flush=True)

if mode == "question":
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_q1",
        "request":{
            "subtype":"can_use_tool",
            "tool_name":"AskUserQuestion",
            "input":{"questions":[{"header":"Format","question":"Pick format?","options":[{"label":"JSON","description":"Structured"},{"label":"YAML","description":"Readable"}]}]}
        }
    }), flush=True)
    resp = json.loads(sys.stdin.readline())
    ans = resp["response"]["response"]["updatedInput"]["answers"]["Pick format?"]
    print(json.dumps({"type":"stream_event","event":{"delta":{"text":f"Picked: {ans}"}}}), flush=True)
    print(json.dumps({"type":"result","session_id":"claude_sid_42","usage":{"input_tokens":11,"output_tokens":7}}), flush=True)
elif mode == "cancel":
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_c1",
        "request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"never.txt"}}
    }), flush=True)
    # Wait for interrupt or EOF
    sys.stdin.readline()
else:
    target = os.path.join(os.getcwd(), "claude_out.txt")
    print(json.dumps({
        "type":"control_request",
        "request_id":"req_p1",
        "request":{"subtype":"can_use_tool","tool_name":"Write","display_name":"Write","description":target,"input":{"file_path":target,"content":"ok"}}
    }), flush=True)
    resp = json.loads(sys.stdin.readline())
    inner = resp["response"]["response"]
    if inner.get("behavior") == "allow":
        open(target, "w").write("written_by_claude")
        txt = "Allowed and wrote file."
    else:
        txt = f"Denied with note: {inner.get('message', '')}"
    print(json.dumps({"type":"stream_event","event":{"delta":{"text":txt}}}), flush=True)
    print(json.dumps({"type":"result","session_id":"claude_sid_42","usage":{"input_tokens":20,"output_tokens":10}}), flush=True)
"#,
        )?;

    // 1. Allow -> file written!
    let (ctx, _cancel) = h.ctx("claude", PermissionMode::Ask);
    let ev_rx = h.events_tx.subscribe();
    let att = Arc::clone(&h.attention);
    let resolver = tokio::spawn(resolve_next_attention(
        ev_rx,
        att,
        AttentionKind::Permission,
        AttentionDecisionAction::Allow,
        None,
        None,
    ));
    let req = AdapterRunRequest {
        agent_id: "claude".to_owned(),
        model: Some("claude-sonnet-4-6".to_owned()),
        reasoning_effort: None,
        prompt: "Write claude_out.txt".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: h.cwd.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let out = run_bidirectional(&mock, CliDialect::ClaudeCode, None, &req, &ctx, &tx, None).await?;
    let res = resolver.await?.map_err(|e| e.to_string())?;
    assert_eq!(res.item.status, AttentionStatus::Resolved);
    assert_eq!(out.native_session_id.as_deref(), Some("claude_sid_42"));
    assert_eq!(out.tokens_in, 20);
    assert_eq!(out.tokens_out, 10);
    assert_eq!(
        std::fs::read_to_string(h.cwd.join("claude_out.txt"))?,
        "written_by_claude"
    );
    std::fs::remove_file(h.cwd.join("claude_out.txt"))?;

    // 2. Deny with inline note -> file NOT written & inline note delivered!
    let ev_rx2 = h.events_tx.subscribe();
    let att2 = Arc::clone(&h.attention);
    let resolver2 = tokio::spawn(resolve_next_attention(
        ev_rx2,
        att2,
        AttentionKind::Permission,
        AttentionDecisionAction::Deny,
        None,
        Some("Use readonly config instead".to_owned()),
    ));
    let out2 =
        run_bidirectional(&mock, CliDialect::ClaudeCode, None, &req, &ctx, &tx, None).await?;
    let res2 = resolver2.await?.map_err(|e| e.to_string())?;
    assert_eq!(
        res2.item.decision.as_ref().map(|d| d.note_delivery),
        Some(NoteDeliveryMode::InlineWithResponse)
    );
    assert!(!h.cwd.join("claude_out.txt").exists());
    assert!(out2.full_text.contains("Use readonly config instead"));

    // 3. AskUserQuestion -> AttentionKind::Question!
    let prepared_q = PreparedBridgeEnv {
        env: vec![("MOCK_MODE".to_owned(), "question".to_owned())],
        prefix_args: Vec::new(),
        mcp_cli_args: Vec::new(),
        acp_mcp_servers: Vec::new(),
        scoped_file_arg: None,
        resolved_model: Some("claude-sonnet-4-6".to_owned()),
        using_gateway: false,
        _guards: Vec::new(),
    };
    let ev_rx3 = h.events_tx.subscribe();
    let att3 = Arc::clone(&h.attention);
    let resolver3 = tokio::spawn(resolve_next_attention(
        ev_rx3,
        att3,
        AttentionKind::Question,
        AttentionDecisionAction::Answer,
        Some("JSON".to_owned()),
        None,
    ));
    let out3 = claude::run(&mock, &req, &ctx, &prepared_q, PermissionMode::Ask, &tx).await?;
    let _ = resolver3.await?.map_err(|e| e.to_string())?;
    assert!(out3.full_text.contains("Picked: JSON"));

    // 4. Cancel while awaiting permission -> item expires cleanly!
    let (ctx_c, cancel_tx) = h.ctx("claude", PermissionMode::Ask);
    let prepared_c = PreparedBridgeEnv {
        env: vec![("MOCK_MODE".to_owned(), "cancel".to_owned())],
        prefix_args: Vec::new(),
        mcp_cli_args: Vec::new(),
        acp_mcp_servers: Vec::new(),
        scoped_file_arg: None,
        resolved_model: None,
        using_gateway: false,
        _guards: Vec::new(),
    };
    let mut ev_rx4 = h.events_tx.subscribe();
    let canceller = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(25);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok((_, PushEvent::AttentionChanged(it)))) =
                tokio::time::timeout(std::time::Duration::from_secs(2), ev_rx4.recv()).await
                && it.status == AttentionStatus::Pending
            {
                let _ = cancel_tx.send(true);
                return Some(it.id);
            }
        }
        None
    });
    let cancelled_res =
        claude::run(&mock, &req, &ctx_c, &prepared_c, PermissionMode::Ask, &tx).await;
    assert!(cancelled_res.is_err());
    let cancelled_id = canceller
        .await?
        .ok_or("no pending item observed before cancel")?;
    let after = h.store.get_attention_item(&cancelled_id)?;
    assert_eq!(after.status, AttentionStatus::Expired);
    Ok(())
}

#[tokio::test]
async fn codex_working_agent_preserves_its_prompt_and_shares_only_public_board_evidence()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::infra::event_bus::BoardInput;
    for enabled in [false, true] {
        let h = TestBridgeHarness::new("codex")?;
        let mock = h.write_mock_script("mock_codex_board.py", r#"#!/usr/bin/env python3
import json, sys
def send(o): print(json.dumps(o), flush=True)
def completed(item): send({"method":"item/completed","params":{"item":item}})
for line in sys.stdin:
    msg = json.loads(line)
    m, p = msg.get("method"), msg.get("params", {})
    if m == "initialize":
        send({"id":msg["id"],"result":{"userAgent":"mock-codex"}})
    elif m in ("thread/start", "thread/resume"):
        assert p["developerInstructions"] == "native context"
        assert "additionalContext" not in p and "dynamicTools" not in p
        send({"id":msg["id"],"result":{"thread":{"id":"native"},"model":"selected-model"}})
    elif m == "turn/start":
        assert p["input"] == [{"type":"text", "text":"user question"}]
        assert "additionalContext" not in p
        send({"id":msg["id"],"result":{"turn":{"id":"t","status":"inProgress"}}})
        send({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":21,"outputTokens":9}}}})
        send({"method":"turn/plan/updated","params":{"plan":[{"step":"inspect","status":"inProgress"}]}})
        completed({"type":"reasoning","text":"private reasoning"})
        completed({"type":"agentMessage","phase":"commentary","text":"measuring storage"})
        item = {"type":"mcpToolCall","id":"c","server":"legato_hub","tool":"js","arguments":{"title":"Read disk usage"}}
        send({"method":"item/started","params":{"item":item}})
        completed(dict(item, result={"structuredContent":{"free":"42 GB","token":"hidden"}}))
        send({"method":"item/agentMessage/delta","params":{"delta":"normal response"}})
        completed({"type":"agentMessage","phase":"final_answer","text":"normal response"})
        send({"method":"turn/completed","params":{"turn":{"id":"t","status":"completed"}}})
        break
"#)?;
        let req = AdapterRunRequest {
            agent_id: "codex".into(),
            model: None,
            reasoning_effort: None,
            prompt: "user question".into(),
            system_context: Some("native context".into()),
            resume_session_id: enabled.then(|| "native".into()),
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: h.cwd.clone(),
            role_label: "Test".into(),
            binding_override: None,
            attention_ctx: None,
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (mut ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
        let node = h.store.update_run_node(
            &h.node_id,
            NodeStatus::Running,
            None,
            None,
            None,
            None,
            None,
        )?;
        ctx.native_session_epoch = Some(node.attempt_epoch);
        let bus = ctx.attention.publisher();
        let (send, mut recv) = mpsc::unbounded_channel();
        bus.connect_boards(move |_, signal| {
            let _ = send.send(signal);
        });
        bus.mark_board(&h.run_id, enabled);
        let mut events = h.events_tx.subscribe();
        let (tx, _rx) = mpsc::unbounded_channel();
        let out = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
        assert_eq!(out.full_text, "normal response");
        assert!(matches!(recv.try_recv()?, BoardInput::Model { options, .. }
            if options.model.as_deref() == Some("selected-model")
                && options.binding == Some(AgentBinding::NativeOfficial)));
        if enabled {
            assert!(matches!(recv.try_recv()?, BoardInput::Public { text, .. }
                if text == "measuring storage"));
            assert!(
                matches!(recv.try_recv()?, BoardInput::Detail { call, text, .. }
                if call == "c" && text == r#"{"free":"42 GB"}"#)
            );
        }
        assert!(recv.try_recv().is_err());
        let mut labels = vec![];
        let mut plan = None;
        while let Ok((_, event)) = events.try_recv() {
            if let PushEvent::RunActivity(a) = event {
                assert!(!a.detail.as_deref().unwrap_or_default().contains("42 GB"));
                if a.tool_call_id.is_some() {
                    labels.push(a.tool_title);
                } else if a.kind == legato_protocol::RunActivityKind::PlanUpdated {
                    plan = a.detail;
                }
            }
        }
        assert_eq!(plan.as_deref(), Some("▶ inspect"));
        assert_eq!(
            labels,
            [
                Some("Read disk usage".into()),
                Some("Read disk usage".into())
            ]
        );
    }
    Ok(())
}

#[test]
fn codex_board_detail_is_bounded_and_omits_secrets_and_non_text_content() {
    use crate::infra::event_bus::BOARD_DETAIL_MAX_BYTES;
    use serde_json::json;
    let detail = |item| codex::board_detail(&item);
    let data = json!({"result":{
        "structuredContent":{"items":[{"size":42,"password":"private"}],"arguments":{"script":"private"}},
        "content":[{"type":"text","text":"fallback"}]
    }});
    assert_eq!(detail(data).as_deref(), Some(r#"{"items":[{"size":42}]}"#));
    assert_eq!(
        detail(json!({"error":{"message":"failed: Bearer abc123"}})).as_deref(),
        Some("failed: Bearer [REDACTED]")
    );
    assert_eq!(
        detail(json!({"type":"commandExecution","aggregatedOutput":"12 GB\nAPI_KEY=abc"}))
            .as_deref(),
        Some("12 GB\n[REDACTED]")
    );
    assert!(
        detail(
            json!({"type":"commandExecution","commandActions":[{"type":"read"}],
        "aggregatedOutput":"source file"})
        )
        .is_none()
    );
    let result = detail(json!({"result":{"content":[
        {"type":"image","data":"private"},
        {"type":"resource","text":"private"},
        {"type":"text","text":"容量".repeat(BOARD_DETAIL_MAX_BYTES)}
    ]}}))
    .unwrap_or_default();
    assert!(result.starts_with("容量"));
    assert!(result.len() <= BOARD_DETAIL_MAX_BYTES && result.len() > BOARD_DETAIL_MAX_BYTES - 4);
}

#[tokio::test]
async fn codex_standalone_reads_stay_sandboxed_across_resume_and_respect_guardrails()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let h = TestBridgeHarness::new("codex")?;
    let mock = h.write_mock_script(
        "readonly.py",
        r#"#!/usr/bin/env python3
import json, sys
def send(o): print(json.dumps(o), flush=True)
for line in sys.stdin:
    msg = json.loads(line)
    m, p = msg.get("method"), msg.get("params", {})
    if m == "initialize":
        send({"id":1,"result":{}})
    elif m in ("thread/start", "thread/resume"):
        assert p["sandbox"] == "read-only"
        policy = p["approvalPolicy"]
        sandbox = {"type":"readOnly","networkAccess":p.get("threadId") == "unsafe"}
        send({"id":msg["id"],"result":{"thread":{"id":"native"},"sandbox":sandbox,"approvalPolicy":policy}})
    elif m == "turn/start":
        assert p["approvalPolicy"] == policy and p["sandbox"] == "read-only"
        send({"id":4,"result":{"turn":{"id":"turn","status":"inProgress"}}})
        if policy == "on-request":
            send({"id":55,"method":"item/commandExecution/requestApproval","params":{"command":"pwd"}})
            assert json.loads(sys.stdin.readline())["result"]["decision"] == "decline"
        send({"method":"item/agentMessage/delta","params":{"delta":policy}})
        send({"method":"turn/completed","params":{"turn":{"id":"turn","status":"completed"}}})
        break
"#,
    )?;
    let (ctx, _cancel) = h.ctx("codex", PermissionMode::ReadOnly);
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut req = AdapterRunRequest {
        agent_id: "codex".into(),
        model: None,
        reasoning_effort: None,
        prompt: "df -h /".into(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::ReadOnly,
        cwd: h.cwd.clone(),
        role_label: "Test".into(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    for (resume, policy, expected) in [
        (None, "untrusted", "untrusted"),
        (None, "on-request", "on-request"),
        (Some("native"), "on-request", "on-request"),
        (Some("unsafe"), "on-request", "blocked"),
        (Some("guarded"), "on-request", "untrusted"),
    ] {
        if resume == Some("guarded") {
            h.store.upsert_policy_rule(&serde_json::from_value(json!({
                "name":"guard", "effect":"deny", "scope":{"kind":"run","run_id":h.run_id},
                "target":{"kind":"command_exec","command_pattern":"df *"}
            }))?)?;
        }
        req.resume_session_id = resume.map(str::to_owned);
        req.native_permission = Some(serde_json::from_value(json!({
            "kind":"dimensions", "values":{"sandbox":"read-only","approval_policy":policy}
        }))?);
        let out = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await;
        if expected == "blocked" {
            assert!(out.is_err_and(|e| e.detail.contains("read-only sandbox")));
        } else {
            assert_eq!(out?.full_text, expected);
        }
    }
    Ok(())
}

#[tokio::test]
async fn codex_bridge_handles_command_approval_deny_and_user_input()
-> Result<(), Box<dyn std::error::Error>> {
    let h = TestBridgeHarness::new("codex")?;
    let mock = h.write_mock_script(
            "mock_codex.py",
            r#"#!/usr/bin/env python3
import json, os, sys

mode = os.environ.get("MOCK_MODE", "cmd")
def send(o): print(json.dumps(o), flush=True)

for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"userAgent":"mock-codex"}})
    elif m == "thread/start":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"thread":{"id":"codex_thr_99"}}})
    elif m == "turn/start":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"turn":{"id":"turn_1","status":"inProgress"}}})
        if mode == "question":
            send({"jsonrpc":"2.0","id":50,"method":"item/tool/requestUserInput","params":{"questions":[{"id":"q1","header":"Target","question":"Which env?","options":[{"label":"staging","description":"safe"}]}]}})
            ans_msg = json.loads(sys.stdin.readline())
            chosen = ans_msg["result"]["answers"]["q1"]["answers"][0]
            send({"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":f"Env={chosen}"}})
            send({"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"turn_1","status":"completed"}}})
            break
        else:
            target = os.path.join(os.getcwd(), "codex_out.txt")
            send({"jsonrpc":"2.0","id":51,"method":"item/commandExecution/requestApproval","params":{"command":f"echo ok > {target}","cwd":os.getcwd(),"reason":"Write file"}})
            dec_msg = json.loads(sys.stdin.readline())
            dec = dec_msg["result"]["decision"]
            if dec == "accept":
                open(target, "w").write("written_by_codex")
                delta = "Codex wrote file"
            else:
                delta = "Codex declined"
            send({"jsonrpc":"2.0","method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":30,"outputTokens":15}}}})
            send({"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":delta}})
            send({"jsonrpc":"2.0","method":"turn/completed","params":{"turn":{"id":"turn_1","status":"completed"}}})
            break
"#,
        )?;

    let (ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
    let req = AdapterRunRequest {
        agent_id: "codex".to_owned(),
        model: Some("gpt-5.3-codex".to_owned()),
        reasoning_effort: None,
        prompt: "Write codex_out.txt".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: h.cwd.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();

    // 1. Allow -> writes file + captures threadId & tokens!
    let ev_rx = h.events_tx.subscribe();
    let resolver = tokio::spawn(resolve_next_attention(
        ev_rx,
        Arc::clone(&h.attention),
        AttentionKind::Permission,
        AttentionDecisionAction::Allow,
        None,
        Some("Check formatting next".to_owned()),
    ));
    let out = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
    let res = resolver.await?.map_err(|e| e.to_string())?;
    assert_eq!(
        res.item.decision.as_ref().map(|d| d.note_delivery),
        Some(NoteDeliveryMode::QueuedAsNextMessage)
    );
    assert_eq!(out.native_session_id.as_deref(), Some("codex_thr_99"));
    assert_eq!(out.tokens_in, 30);
    assert_eq!(out.tokens_out, 15);
    assert_eq!(
        std::fs::read_to_string(h.cwd.join("codex_out.txt"))?,
        "written_by_codex"
    );
    std::fs::remove_file(h.cwd.join("codex_out.txt"))?;

    // 2. Deny -> file NOT written!
    let ev_rx2 = h.events_tx.subscribe();
    let resolver2 = tokio::spawn(resolve_next_attention(
        ev_rx2,
        Arc::clone(&h.attention),
        AttentionKind::Permission,
        AttentionDecisionAction::Deny,
        None,
        None,
    ));
    let out2 = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
    let _ = resolver2.await?.map_err(|e| e.to_string())?;
    assert!(!h.cwd.join("codex_out.txt").exists());
    assert!(out2.full_text.contains("Codex declined"));

    // 3. item/tool/requestUserInput -> AttentionKind::Question!
    let prepared_q = PreparedBridgeEnv {
        env: vec![("MOCK_MODE".to_owned(), "question".to_owned())],
        prefix_args: Vec::new(),
        mcp_cli_args: Vec::new(),
        acp_mcp_servers: Vec::new(),
        scoped_file_arg: None,
        resolved_model: None,
        using_gateway: false,
        _guards: Vec::new(),
    };
    let ev_rx3 = h.events_tx.subscribe();
    let resolver3 = tokio::spawn(resolve_next_attention(
        ev_rx3,
        Arc::clone(&h.attention),
        AttentionKind::Question,
        AttentionDecisionAction::Answer,
        Some("staging".to_owned()),
        None,
    ));
    let out3 = codex::run(&mock, &req, &ctx, &prepared_q, PermissionMode::Ask, &tx).await?;
    let _ = resolver3.await?.map_err(|e| e.to_string())?;
    assert!(out3.full_text.contains("Env=staging"));
    Ok(())
}

#[tokio::test]
async fn codex_mcp_titles_follow_the_call_and_survive_preview_refresh()
-> Result<(), Box<dyn std::error::Error>> {
    let h = TestBridgeHarness::new("codex")?;
    h.store
        .append_run_prompt(&h.thread_id, &h.run_id, "scan", Some("scan"))?;
    h.store
        .set_thread_active_run(&h.thread_id, Some(&h.run_id))?;
    h.store
        .update_run_status(&h.run_id, RunStatus::Running, None, None, None)?;
    let mock = h.write_mock_script("mock_mcp.py", r#"#!/usr/bin/env python3
import json, sys
def send(o): print(json.dumps(o), flush=True)
def event(method, id, **fields):
    item = dict(type="mcpToolCall", id=id, server="probe", tool="js", **fields)
    send({"method":"item/"+method, "params":{"item":item}})
for line in sys.stdin:
    msg=json.loads(line)
    if msg["method"]=="initialize":
        send({"id":msg["id"],"result":{"userAgent":"mock"}})
    elif msg["method"]=="thread/start":
        send({"id":msg["id"],"result":{"thread":{"id":"probe"}}})
    elif msg["method"]=="turn/start":
        send({"id":msg["id"],"result":{"turn":{"id":"turn"}}})
        event("started", "a", arguments={"title":"  读取主卷容量\n 和可用空间  ", "code":"PRIVATE_SCRIPT"})
        event("started", "b", arguments={"title":"    "})
        event("completed", "b", status="failed", error={"message":"PRIVATE_ERROR"})
        event("started", "c", arguments={"title":"TOKEN=PRIVATE_TOKEN"})
        event("completed", "c", status="completed", arguments={"title":42})
        event("completed", "a", status="completed", durationMs=24, result={"content":[{"type":"text","text":"PRIVATE_OUTPUT"}]})
        send({"method":"turn/completed","params":{"turn":{"id":"turn","status":"completed"}}})
        break
"#)?;
    let (ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
    let req = AdapterRunRequest {
        agent_id: "codex".into(),
        model: None,
        reasoning_effort: None,
        prompt: "scan".into(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: h.cwd.clone(),
        role_label: "test".into(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let mut updates = h.events_tx.subscribe();
    run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await?;
    let mut events = Vec::new();
    while let Ok((_, event)) = updates.try_recv() {
        if let PushEvent::RunActivity(a) = event {
            events.push(a);
        }
    }
    assert_eq!(events.len(), 6);
    assert!(events.iter().all(|e| e.label == "js"));
    assert!(!serde_json::to_string(&events)?.contains("PRIVATE"));
    let title = Some("读取主卷容量 和可用空间");
    assert_eq!(events[0].tool_title.as_deref(), title);
    assert_eq!(events[1].tool_title, None);
    assert_eq!(events[2].status.as_deref(), Some("failed"));
    assert_eq!(events[2].tool_title, None);
    assert_eq!(events[5].tool_call_id.as_deref(), Some("a"));
    assert_eq!(events[5].tool_title.as_deref(), title);
    assert_eq!(events[5].duration_ms, Some(24));
    let rows = h.store.thread_previews(Some(&[h.thread_id]))?;
    assert_eq!(rows[0].current_action.as_deref(), title);
    assert_eq!(
        h.store.thread_previews(None)?[0].current_action.as_deref(),
        Some("js")
    );
    Ok(())
}

#[tokio::test]
async fn acp_bridge_covers_agy_kimi_opencode_dsh_permissions_and_gateway_injection()
-> Result<(), Box<dyn std::error::Error>> {
    let h = TestBridgeHarness::new("kimi")?;
    let vault = Arc::new(ProviderVault::open(h._dir.path().join("gw"))?);
    vault.upsert_provider(
        ProviderRecord {
            id: "prov_bridge".to_owned(),
            name: "Bridge Mock".to_owned(),
            preset_id: None,
            protocol: WireProtocol::OpenAiChat,
            base_url: "http://127.0.0.1:1/v1".to_owned(),
            enabled: true,
            models: vec!["bridge-model".to_owned()],
            default_model: Some("bridge-model".to_owned()),
            extra_headers: std::collections::HashMap::new(),
            created_at: 0,
            updated_at: 0,
        },
        Some("sk-test".to_owned()),
    )?;
    let gw_handle = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

    let mock = h.write_mock_script(
            "mock_acp.py",
            r#"#!/usr/bin/env python3
import json, os, sys

def send(o): print(json.dumps(o), flush=True)

# Assert gateway env isolation based on args!
argv = sys.argv[1:]
if "acp" in argv and "--disable-telemetry" in argv:
    assert os.environ.get("GOOGLE_GEMINI_BASE_URL"), "agy missing GOOGLE_GEMINI_BASE_URL"
    assert os.path.isfile(os.path.join(os.environ["HOME"], ".gemini", "antigravity-cli", "settings.json")), "agy missing isolated HOME settings"
elif "--profile" in argv and "acp" in argv:
    assert os.environ.get("DSH_HOME"), "dsh missing DSH_HOME"
    p_idx = argv.index("--patch")
    patch_txt = open(argv[p_idx + 1]).read()
    assert "- id: acp" in patch_txt, "dsh patch missing acp plugin block"
elif "--cwd" in argv:
    cfg = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    assert cfg["permission"] == "ask", "opencode missing permission=ask"
    assert cfg["provider"]["legato"]["models"]["bridge-model"]["tool_call"] is True, "opencode missing tool_call=True"
else:
    cfg_txt = open(os.path.join(os.environ["KIMI_CODE_HOME"], "config.toml")).read()
    assert 'protocol = "openai"' in cfg_txt, "kimi missing protocol=openai"

for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":True}}})
    elif m == "session/new":
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"sessionId":"acp_sid_7"}})
    elif m == "session/prompt":
        target = os.path.join(os.getcwd(), "acp_out.txt")
        send({
            "jsonrpc":"2.0","id":99,"method":"session/request_permission",
            "params":{
                "sessionId":"acp_sid_7",
                "toolCall":{"toolCallId":"tc1","title":f"write {target}","kind":"edit"},
                "options":[
                    {"optionId":"once","kind":"allow_once","name":"Allow once"},
                    {"optionId":"always","kind":"allow_always","name":"Allow always"},
                    {"optionId":"reject","kind":"reject_once","name":"Reject"}
                ]
            }
        })
        resp = json.loads(sys.stdin.readline())
        oid = resp["result"]["outcome"].get("optionId")
        if oid in ("once", "always"):
            open(target, "w").write("acp_ok")
            txt = "ACP approved"
        else:
            txt = "ACP rejected"
        send({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp_sid_7","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":txt}}}})
        send({"jsonrpc":"2.0","id":msg["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":9,"outputTokens":4}}})
        break
"#,
        )?;

    for agent_id in ["agy", "kimi", "opencode", "dsh"] {
        let (ctx, _cancel) = h.ctx(agent_id, PermissionMode::Ask);
        let req = AdapterRunRequest {
            agent_id: agent_id.to_owned(),
            model: Some("bridge-model".to_owned()),
            reasoning_effort: None,
            prompt: "Write acp_out.txt".to_owned(),
            system_context: None,
            resume_session_id: None,
            isolation_mode: IsolationMode::DirectSnapshot,
            cwd: h.cwd.clone(),
            role_label: "Test".to_owned(),
            binding_override: Some(AgentBinding::LegatoGateway {
                target_id: "prov_bridge".to_owned(),
                default_model: Some("bridge-model".to_owned()),
            }),
            attention_ctx: None,
            mcp_injection: None,
            native_permission: None,
            disable_claude_auto_memory: false,
        };
        let (tx, _rx) = mpsc::unbounded_channel();

        // Allow -> writes file!
        let ev_rx = h.events_tx.subscribe();
        let resolver = tokio::spawn(resolve_next_attention(
            ev_rx,
            Arc::clone(&h.attention),
            AttentionKind::Permission,
            AttentionDecisionAction::Allow,
            None,
            None,
        ));
        let out = run_bidirectional(
            &mock,
            CliDialect::GenericAcp,
            Some(&gw_handle.runtime),
            &req,
            &ctx,
            &tx,
            None,
        )
        .await?;
        let _ = resolver.await?.map_err(|e| e.to_string())?;
        assert_eq!(out.native_session_id.as_deref(), Some("acp_sid_7"));
        assert_eq!(out.tokens_in, 9);
        assert_eq!(out.tokens_out, 4);
        assert_eq!(
            std::fs::read_to_string(h.cwd.join("acp_out.txt"))?,
            "acp_ok",
            "ACP harness `{agent_id}` did not write after allow"
        );
        std::fs::remove_file(h.cwd.join("acp_out.txt"))?;

        // Deny -> file NOT written!
        let ev_rx2 = h.events_tx.subscribe();
        let resolver2 = tokio::spawn(resolve_next_attention(
            ev_rx2,
            Arc::clone(&h.attention),
            AttentionKind::Permission,
            AttentionDecisionAction::Deny,
            None,
            None,
        ));
        let out2 = run_bidirectional(
            &mock,
            CliDialect::GenericAcp,
            Some(&gw_handle.runtime),
            &req,
            &ctx,
            &tx,
            None,
        )
        .await?;
        let _ = resolver2.await?.map_err(|e| e.to_string())?;
        assert!(
            !h.cwd.join("acp_out.txt").exists(),
            "ACP harness `{agent_id}` wrote file despite deny!"
        );
        assert!(out2.full_text.contains("ACP rejected"));
    }

    gw_handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn pi_bridge_handles_rpc_streaming_extension_ui_and_readonly_tools()
-> Result<(), Box<dyn std::error::Error>> {
    let h = TestBridgeHarness::new("pi")?;
    let mock = h.write_mock_script(
            "mock_pi.py",
            r#"#!/usr/bin/env python3
import json, sys

argv = sys.argv[1:]
assert "--mode" in argv and "rpc" in argv
if "--tools" in argv:
    tools_val = argv[argv.index("--tools") + 1]
    assert tools_val == "read,grep,find,ls", f"unexpected tools: {tools_val}"

cmd = json.loads(sys.stdin.readline())
assert cmd["type"] == "prompt"
print(json.dumps({"id":cmd["id"],"type":"response","command":"prompt","success":True,"data":{"disposition":"started"}}), flush=True)

if "--tools" not in argv:
    # Trigger extension_ui_request confirm dialog!
    print(json.dumps({"type":"extension_ui_request","id":"ui_1","method":"confirm","title":"Run deploy hook?","message":"Deploy to staging"}), flush=True)
    resp = json.loads(sys.stdin.readline())
    assert resp["type"] == "extension_ui_response" and resp["id"] == "ui_1"
    txt = "Pi confirmed!" if resp.get("confirmed") else "Pi declined!"
else:
    txt = "Pi read-only ok"

print(json.dumps({"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":txt}}), flush=True)
print(json.dumps({"type":"message_end","message":{"usage":{"input":14,"output":8}}}), flush=True)
print(json.dumps({"type":"agent_settled"}), flush=True)
"#,
        )?;

    let req = AdapterRunRequest {
        agent_id: "pi".to_owned(),
        model: None,
        reasoning_effort: None,
        prompt: "Run extension task".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: h.cwd.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();

    // 1. Extension UI confirm -> bridged through AttentionBus!
    let (ctx, _cancel) = h.ctx("pi", PermissionMode::Ask);
    let ev_rx = h.events_tx.subscribe();
    let resolver = tokio::spawn(resolve_next_attention(
        ev_rx,
        Arc::clone(&h.attention),
        AttentionKind::Permission,
        AttentionDecisionAction::Allow,
        None,
        None,
    ));
    let out = run_bidirectional(&mock, CliDialect::GenericAcp, None, &req, &ctx, &tx, None).await?;
    let _ = resolver.await?.map_err(|e| e.to_string())?;
    assert_eq!(out.full_text, "Pi confirmed!");
    assert_eq!(out.tokens_in, 14);
    assert_eq!(out.tokens_out, 8);

    // 2. ReadOnly mode passes `--tools read,grep,find,ls` honestly!
    let mut req_ro = req;
    req_ro.isolation_mode = IsolationMode::ReadOnly;
    let (ctx_ro, _cancel2) = h.ctx("pi", PermissionMode::ReadOnly);
    let out_ro = run_bidirectional(
        &mock,
        CliDialect::GenericAcp,
        None,
        &req_ro,
        &ctx_ro,
        &tx,
        None,
    )
    .await?;
    assert_eq!(out_ro.full_text, "Pi read-only ok");
    Ok(())
}

fn sha256_dir_snapshot(dir: &Path) -> Result<Option<String>, Box<dyn std::error::Error>> {
    if !dir.exists() {
        return Ok(None);
    }
    fn collect(cur: &Path, depth: usize, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        if depth > 3 {
            return Ok(());
        }
        for entry in std::fs::read_dir(cur)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            // Skip massive live runtime session/log/cache stores maintained by other running desktop apps.
            if matches!(
                name.as_str(),
                "sessions"
                    | "archived_sessions"
                    | "cache"
                    | "log"
                    | "logs"
                    | "debug"
                    | "telemetry"
                    | "projects"
                    | "generated_images"
                    | "attachments"
                    | "language-servers"
                    | "browser"
                    | "computer-use"
                    | "ipc"
                    | "app-server-daemon"
                    | "app-server-control"
            ) {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path)?;
            if meta.file_type().is_dir() {
                collect(&path, depth + 1, out)?;
            } else if meta.file_type().is_file() {
                if name.ends_with(".sqlite")
                    || name.ends_with(".sqlite-wal")
                    || name.ends_with(".sqlite-shm")
                    || name.ends_with(".db")
                    || name.ends_with(".db-wal")
                    || name.ends_with(".db-shm")
                    || name.ends_with(".lock")
                    || name.ends_with(".log")
                    || name.ends_with(".jsonl")
                    || meta.len() > 4 * 1024 * 1024
                {
                    continue;
                }
                out.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(dir, 0, &mut files)?;
    files.sort();
    let mut child = std::process::Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    {
        use std::io::Write;
        let stdin = child.stdin.as_mut().ok_or("shasum stdin")?;
        for f in files {
            let rel = f.strip_prefix(dir).unwrap_or(&f);
            let bytes = std::fs::read(&f)?;
            let _ = writeln!(stdin, "FILE:{} LEN:{}", rel.display(), bytes.len());
            let _ = stdin.write_all(&bytes);
            let _ = stdin.write_all(b"\n");
        }
    }
    let output = child.wait_with_output()?;
    let hex = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_owned();
    Ok(Some(hex))
}

fn find_real_cli(name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(name));
        }
    }
    if let Some(home) = home_dir() {
        candidates.push(home.join(".kimi-code/bin").join(name));
        candidates.push(home.join(".local/bin").join(name));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
    candidates.into_iter().find(|p| p.is_file())
}

/// Real-machine verification across ALL 7 installed CLIs (`claude`, `codex`, `agy`, `kimi`,
/// `opencode`, `dsh`, `pi`) routed through Legato Gateway + deterministic local mock LLM:
/// - Snapshots SHA-256 of every real global CLI config dir BEFORE & AFTER and asserts ZERO mutation.
/// - For the 6 permission-capable Harnesses: verifies Ask + Allow -> file written AND Ask + Deny -> file NOT written.
/// - For `pi`: verifies real `pi --mode rpc` streaming + `ReadOnly` `--tools read,grep,find,ls` restriction + honest `tool_permissions == false`.
#[tokio::test]
#[ignore = "Requires real installed CLIs on local machine; run with --ignored --nocapture"]
async fn live_all_seven_clis_permission_and_isolation_probe()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_gateway::{ProviderRecord, ProviderVault, WireProtocol};
    use serde_json::Value;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let real_home = home_dir().ok_or("HOME missing")?;
    let guarded_dirs = [
        ("claude", real_home.join(".claude")),
        ("codex", real_home.join(".codex")),
        ("kimi", real_home.join(".kimi-code")),
        ("opencode", real_home.join(".config/opencode")),
        ("pi", real_home.join(".pi")),
        ("dsh", real_home.join(".dsh")),
        ("agy", real_home.join(".gemini/antigravity-cli")),
        ("magpie", real_home.join(".magpie")),
    ];
    let mut before_hashes = std::collections::BTreeMap::new();
    for (name, dir) in &guarded_dirs {
        let h = sha256_dir_snapshot(dir)?;
        eprintln!("[ISO BEFORE] {name:10} {:?} => {:?}", dir, h);
        before_hashes.insert(*name, h);
    }

    // Shared state controlling the deterministic local mock LLM upstream.
    #[derive(Default)]
    struct MockLlmState {
        tool_called: AtomicBool,
        agent: Mutex<String>,
        target_file: Mutex<String>,
        seen_tools: Mutex<Vec<String>>,
    }
    let llm_state = Arc::new(MockLlmState::default());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let llm_port = listener.local_addr()?.port();
    let llm_state_srv = Arc::clone(&llm_state);

    let srv_task = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let st = Arc::clone(&llm_state_srv);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let header_end;
                loop {
                    let Ok(n) = sock.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = pos + 4;
                        break;
                    }
                }
                let headers_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
                let req_line = headers_str.lines().next().unwrap_or("");
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let is_chunked = headers_str
                    .to_ascii_lowercase()
                    .contains("transfer-encoding: chunked");
                let content_len: usize = headers_str
                    .lines()
                    .find_map(|l| {
                        let lower = l.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse().ok())
                    })
                    .unwrap_or(0);

                let body_bytes = if is_chunked {
                    let mut raw = buf[header_end..].to_vec();
                    let mut decoded = Vec::new();
                    loop {
                        while !raw.windows(2).any(|w| w == b"\r\n") {
                            let Ok(n) = sock.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&tmp[..n]);
                        }
                        let Some(crlf) = raw.windows(2).position(|w| w == b"\r\n") else {
                            break;
                        };
                        let size_hex = String::from_utf8_lossy(&raw[..crlf]).trim().to_string();
                        let chunk_len =
                            usize::from_str_radix(size_hex.split(';').next().unwrap_or("0"), 16)
                                .unwrap_or(0);
                        raw.drain(..crlf + 2);
                        if chunk_len == 0 {
                            break;
                        }
                        while raw.len() < chunk_len + 2 {
                            let Ok(n) = sock.read(&mut tmp).await else {
                                return;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&tmp[..n]);
                        }
                        let take = chunk_len.min(raw.len());
                        decoded.extend_from_slice(&raw[..take]);
                        let drain_len = (chunk_len + 2).min(raw.len());
                        raw.drain(..drain_len);
                    }
                    decoded
                } else {
                    let mut body = buf[header_end..].to_vec();
                    while body.len() < content_len {
                        let Ok(n) = sock.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&tmp[..n]);
                    }
                    body
                };

                let req_json: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);
                let agent = st.agent.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let target = st
                    .target_file
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let has_tools = req_json
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());
                let should_call_tool =
                    agent != "pi" && has_tools && !st.tool_called.swap(true, Ordering::SeqCst);
                eprintln!(
                    "[MOCK HTTP] agent={agent} has_tools={has_tools} call_tool={should_call_tool} path={path}"
                );

                // Record advertised OpenAI tool names for inspection (critical for Pi ReadOnly proof).
                if let Some(tools) = req_json.get("tools").and_then(Value::as_array) {
                    let mut names = Vec::new();
                    for t in tools {
                        if let Some(n) = t
                            .pointer("/function/name")
                            .and_then(Value::as_str)
                            .or_else(|| t.get("name").and_then(Value::as_str))
                        {
                            names.push(n.to_owned());
                        }
                    }
                    if !names.is_empty() {
                        *st.seen_tools.lock().unwrap_or_else(|e| e.into_inner()) = names;
                    }
                }

                let sse_body = if path.contains("/messages") {
                    // Anthropic Messages SSE (Claude Code)
                    if should_call_tool {
                        let input_json = serde_json::json!({
                            "file_path": target,
                            "content": format!("live_ok_{agent}")
                        })
                        .to_string();
                        format!(
                            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-sonnet-4-6\",\"stop_reason\":null,\"usage\":{{\"input_tokens\":10,\"output_tokens\":1}}}}}}\n\n\
                                 event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_live_1\",\"name\":\"Write\",\"input\":{{}}}}}}\n\n\
                                 event: content_block_delta\ndata: {}\n\n\
                                 event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                                 event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\",\"stop_sequence\":null}},\"usage\":{{\"output_tokens\":12}}}}\n\n\
                                 event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                            serde_json::json!({
                                "type": "content_block_delta",
                                "index": 0,
                                "delta": { "type": "input_json_delta", "partial_json": input_json }
                            })
                        )
                    } else {
                        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-sonnet-4-6\",\"stop_reason\":null,\"usage\":{\"input_tokens\":15,\"output_tokens\":1}}}\n\n\
                             event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
                             event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Claude live done.\"}}\n\n\
                             event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
                             event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":5}}\n\n\
                             event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_owned()
                    }
                } else if path.contains("/responses") {
                    // OpenAI Responses SSE (Codex app-server)
                    if should_call_tool {
                        let args = serde_json::json!({
                            "cmd": format!("printf 'live_ok_{agent}' > '{target}'")
                        })
                        .to_string();
                        format!(
                            "event: response.created\ndata: {{\"type\":\"response.created\",\"response\":{{\"id\":\"resp_1\",\"status\":\"in_progress\"}}}}\n\n\
                                 event: response.output_item.added\ndata: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_live_1\",\"name\":\"exec_command\",\"arguments\":\"\"}}}}\n\n\
                                 event: response.function_call_arguments.delta\ndata: {}\n\n\
                                 event: response.output_item.done\ndata: {}\n\n\
                                 event: response.completed\ndata: {{\"type\":\"response.completed\",\"response\":{{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":10,\"total_tokens\":20}}}}}}\n\n",
                            serde_json::json!({
                                "type": "response.function_call_arguments.delta",
                                "item_id": "fc_1",
                                "output_index": 0,
                                "delta": args
                            }),
                            serde_json::json!({
                                "type": "response.output_item.done",
                                "output_index": 0,
                                "item": {
                                    "id": "fc_1",
                                    "type": "function_call",
                                    "call_id": "call_live_1",
                                    "name": "exec_command",
                                    "arguments": args
                                }
                            })
                        )
                    } else {
                        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_2\",\"status\":\"in_progress\"}}\n\n\
                             event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n\
                             event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"Codex live done.\"}\n\n\
                             event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Codex live done.\"}]}}\n\n\
                             event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_2\",\"status\":\"completed\",\"usage\":{\"input_tokens\":12,\"output_tokens\":4,\"total_tokens\":16}}}\n\n".to_owned()
                    }
                } else if path.contains("GenerateContent") || path.contains("generateContent") {
                    // Gemini SSE (Antigravity `agy acp`)
                    let payload = if should_call_tool {
                        let mut picked_name = "run_command".to_owned();
                        let mut cmd_key = "command".to_owned();
                        let mut extra = serde_json::Map::new();
                        if let Some(tools_arr) = req_json.get("tools").and_then(Value::as_array) {
                            let all_decls: Vec<&Value> = tools_arr
                                .iter()
                                .filter_map(|t| {
                                    t.get("functionDeclarations")
                                        .or_else(|| t.get("function_declarations"))
                                        .and_then(Value::as_array)
                                })
                                .flatten()
                                .collect();
                            let names: Vec<&str> = all_decls
                                .iter()
                                .filter_map(|d| d.get("name").and_then(Value::as_str))
                                .collect();
                            eprintln!("[MOCK GEMINI] path={path} tools={names:?}");
                            if let Some(rc) = all_decls.iter().find(|d| {
                                let n = d.get("name").and_then(Value::as_str).unwrap_or("");
                                matches!(n, "run_command" | "run_shell_command" | "bash" | "shell")
                            }) {
                                if let Some(n) = rc.get("name").and_then(Value::as_str) {
                                    picked_name = n.to_owned();
                                }
                                eprintln!("[MOCK GEMINI] picked schema={rc}");
                                if let Some(props) = rc
                                    .pointer("/parameters/properties")
                                    .or_else(|| rc.pointer("/parametersJsonSchema/properties"))
                                    .and_then(Value::as_object)
                                {
                                    if props.contains_key("CommandLine") {
                                        cmd_key = "CommandLine".to_owned();
                                    }
                                    if props.contains_key("description") {
                                        extra.insert(
                                            "description".to_owned(),
                                            Value::String("Write live probe file".to_owned()),
                                        );
                                    }
                                    if props.contains_key("Cwd") {
                                        let parent = Path::new(&target)
                                            .parent()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_else(|| ".".to_owned());
                                        extra.insert("Cwd".to_owned(), Value::String(parent));
                                    }
                                    if props.contains_key("WaitMsBeforeAsync") {
                                        extra.insert(
                                            "WaitMsBeforeAsync".to_owned(),
                                            Value::Number(5000.into()),
                                        );
                                    }
                                    if props.contains_key("toolSummary") {
                                        extra.insert(
                                            "toolSummary".to_owned(),
                                            Value::String("Write live probe file".to_owned()),
                                        );
                                    }
                                    if props.contains_key("SafeToAutoRun") {
                                        extra
                                            .insert("SafeToAutoRun".to_owned(), Value::Bool(false));
                                    }
                                }
                            }
                        }
                        extra.insert(
                            cmd_key,
                            Value::String(format!("printf 'live_ok_{agent}' > '{target}'")),
                        );
                        serde_json::json!({
                            "candidates": [{
                                "content": {
                                    "role": "model",
                                    "parts": [{
                                        "functionCall": {
                                            "name": picked_name,
                                            "args": Value::Object(extra)
                                        }
                                    }]
                                },
                                "finishReason": "STOP"
                            }]
                        })
                    } else {
                        serde_json::json!({
                            "candidates": [{
                                "content": {
                                    "role": "model",
                                    "parts": [{ "text": "Antigravity live done." }]
                                },
                                "finishReason": "STOP"
                            }]
                        })
                    };
                    format!("data: {payload}\n\n")
                } else {
                    // OpenAI Chat Completions SSE (`kimi`, `opencode`, `dsh`, `pi`)
                    if !should_call_tool {
                        let txt = if agent == "pi" {
                            "Pi live RPC streaming ok."
                        } else {
                            "OpenAI-compat live done."
                        };
                        format!(
                            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                            serde_json::json!({
                                "id": "chatcmpl_done",
                                "object": "chat.completion.chunk",
                                "choices": [{"index":0,"delta":{"role":"assistant","content":txt},"finish_reason":null}]
                            }),
                            serde_json::json!({
                                "id": "chatcmpl_done",
                                "object": "chat.completion.chunk",
                                "choices": [{"index":0,"delta":{},"finish_reason":"stop"}],
                                "usage": {"prompt_tokens": 11, "completion_tokens": 5}
                            })
                        )
                    } else {
                        // Dynamically pick the shell execution tool declared by this CLI!
                        let mut tool_name = "bash".to_owned();
                        let mut args_map = serde_json::Map::new();
                        let shell_cmd = format!("printf 'live_ok_{agent}' > '{target}'");
                        if let Some(tools) = req_json.get("tools").and_then(Value::as_array) {
                            let tnames: Vec<&str> = tools
                                .iter()
                                .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str))
                                .collect();
                            eprintln!("[MOCK OAI {agent}] path={path} tools={tnames:?}");
                            let picked = tools.iter().find(|t| {
                                let n = t
                                    .pointer("/function/name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                matches!(
                                    n.to_ascii_lowercase().as_str(),
                                    "shell"
                                        | "bash"
                                        | "exec_command"
                                        | "execute_command"
                                        | "run_shell_command"
                                        | "run_command"
                                )
                            });
                            if let Some(t) = picked {
                                if let Some(n) = t.pointer("/function/name").and_then(Value::as_str)
                                {
                                    tool_name = n.to_owned();
                                }
                                if let Some(props) = t
                                    .pointer("/function/parameters/properties")
                                    .and_then(Value::as_object)
                                {
                                    if props.contains_key("command") {
                                        args_map.insert(
                                            "command".to_owned(),
                                            Value::String(shell_cmd.clone()),
                                        );
                                    } else if props.contains_key("cmd") {
                                        args_map.insert(
                                            "cmd".to_owned(),
                                            Value::String(shell_cmd.clone()),
                                        );
                                    } else {
                                        args_map.insert(
                                            "command".to_owned(),
                                            Value::String(shell_cmd.clone()),
                                        );
                                    }
                                    if props.contains_key("description") {
                                        args_map.insert(
                                            "description".to_owned(),
                                            Value::String("Write live probe file".to_owned()),
                                        );
                                    }
                                    if let Some(sp) = props.get("sandbox_permissions") {
                                        let sp_val = if sp
                                            .get("enum")
                                            .and_then(Value::as_array)
                                            .is_some_and(|arr| {
                                                arr.iter()
                                                    .any(|v| v.as_str() == Some("workspace-write"))
                                            }) {
                                            "workspace-write"
                                        } else {
                                            "require_escalated"
                                        };
                                        args_map.insert(
                                            "sandbox_permissions".to_owned(),
                                            Value::String(sp_val.to_owned()),
                                        );
                                    }
                                    if props.contains_key("justification") {
                                        args_map.insert(
                                            "justification".to_owned(),
                                            Value::String("Write live probe file".to_owned()),
                                        );
                                    }
                                }
                            }
                        }
                        if args_map.is_empty() {
                            args_map.insert("command".to_owned(), Value::String(shell_cmd));
                        }
                        let args_str = Value::Object(args_map).to_string();
                        format!(
                            "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                            serde_json::json!({
                                "id": "chatcmpl_tc",
                                "object": "chat.completion.chunk",
                                "choices": [{
                                    "index": 0,
                                    "delta": {
                                        "role": "assistant",
                                        "tool_calls": [{
                                            "index": 0,
                                            "id": "call_live_1",
                                            "type": "function",
                                            "function": {"name": tool_name, "arguments": args_str}
                                        }]
                                    },
                                    "finish_reason": null
                                }]
                            }),
                            serde_json::json!({
                                "id": "chatcmpl_tc",
                                "object": "chat.completion.chunk",
                                "choices": [{"index":0,"delta":{},"finish_reason":"tool_calls"}]
                            })
                        )
                    }
                };

                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse_body.len(),
                    sse_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });

    let h = TestBridgeHarness::new("live_all_7")?;
    let vault = Arc::new(ProviderVault::open(h._dir.path().join("gw_live"))?);
    let mk_prov = |id: &str, proto: WireProtocol, base: String, model: &str| ProviderRecord {
        id: id.to_owned(),
        name: id.to_owned(),
        preset_id: None,
        protocol: proto,
        base_url: base,
        enabled: true,
        models: vec![model.to_owned()],
        default_model: Some(model.to_owned()),
        extra_headers: std::collections::HashMap::new(),
        created_at: 0,
        updated_at: 0,
    };
    vault.upsert_provider(
        mk_prov(
            "p_anth",
            WireProtocol::Anthropic,
            format!("http://127.0.0.1:{llm_port}"),
            "claude-sonnet-4-6",
        ),
        Some("sk-ant-live-probe".to_owned()),
    )?;
    vault.upsert_provider(
        mk_prov(
            "p_resp",
            WireProtocol::OpenAiResponses,
            format!("http://127.0.0.1:{llm_port}/v1"),
            "gpt-5.3-codex",
        ),
        Some("sk-live-probe".to_owned()),
    )?;
    vault.upsert_provider(
        mk_prov(
            "p_gem",
            WireProtocol::Gemini,
            format!("http://127.0.0.1:{llm_port}"),
            "gemini-2.5-flash",
        ),
        Some("gem-live-probe".to_owned()),
    )?;
    vault.upsert_provider(
        mk_prov(
            "p_oai",
            WireProtocol::OpenAiChat,
            format!("http://127.0.0.1:{llm_port}/v1"),
            "gpt-4o-mini",
        ),
        Some("sk-live-probe".to_owned()),
    )?;
    let gw = legato_gateway::start_gateway(Arc::clone(&vault)).await?;

    let matrix: &[(&str, CliDialect, &str, &str)] = &[
        (
            "claude",
            CliDialect::ClaudeCode,
            "p_anth",
            "claude-sonnet-4-6",
        ),
        ("codex", CliDialect::Codex, "p_resp", "gpt-5.3-codex"),
        ("agy", CliDialect::GenericAcp, "p_gem", "gemini-2.5-flash"),
        ("kimi", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
        ("opencode", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
        ("dsh", CliDialect::GenericAcp, "p_oai", "gpt-4o-mini"),
    ];

    for &(agent_id, dialect, prov_id, model) in matrix {
        let bin = find_real_cli(agent_id)
            .ok_or_else(|| format!("real CLI binary `{agent_id}` not installed on machine"))?;
        eprintln!(
            "\n=== LIVE CLI PERMISSION PROBE: {agent_id} ({}) ===",
            bin.display()
        );

        for (label, action, expect_exists) in [
            ("ALLOW", AttentionDecisionAction::Allow, true),
            ("DENY", AttentionDecisionAction::Deny, false),
        ] {
            let target_path = h.cwd.join(format!("live_{agent_id}_{label}.txt"));
            let _ = std::fs::remove_file(&target_path);
            llm_state.tool_called.store(false, Ordering::SeqCst);
            *llm_state.agent.lock().unwrap_or_else(|e| e.into_inner()) = agent_id.to_owned();
            *llm_state
                .target_file
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = target_path.display().to_string();

            let (ctx, _cancel) = h.ctx(agent_id, PermissionMode::Ask);
            let ev_rx = h.events_tx.subscribe();
            let att = Arc::clone(&h.attention);
            let resolver = tokio::spawn(resolve_next_attention(
                ev_rx,
                att,
                AttentionKind::Permission,
                action,
                None,
                None,
            ));
            let req = AdapterRunRequest {
                agent_id: agent_id.to_owned(),
                model: Some(model.to_owned()),
                reasoning_effort: None,
                prompt: format!("Write {}", target_path.display()),
                system_context: None,
                resume_session_id: None,
                isolation_mode: IsolationMode::DirectSnapshot,
                cwd: h.cwd.clone(),
                role_label: "LiveProbe".to_owned(),
                binding_override: Some(AgentBinding::LegatoGateway {
                    target_id: prov_id.to_owned(),
                    default_model: Some(model.to_owned()),
                }),
                attention_ctx: None,
                mcp_injection: None,
                native_permission: None,
                disable_claude_auto_memory: false,
            };
            let (tx, _rx) = mpsc::unbounded_channel();
            let out = tokio::time::timeout(
                std::time::Duration::from_secs(35),
                run_bidirectional(&bin, dialect, Some(&gw.runtime), &req, &ctx, &tx, None),
            )
            .await
            .map_err(|_| format!("timeout running real CLI `{agent_id}` ({label})"))??;
            eprintln!(
                "[LIVE {agent_id} {label} RAW] reply={:?} stderr={:?}",
                out.full_text.chars().take(200).collect::<String>(),
                out.stderr_diagnostics
                    .as_deref()
                    .map(|s| &s[..s.len().min(300)])
            );

            let res = resolver
                .await?
                .map_err(|e| format!("{agent_id} {label} attention resolve failed: {e}"))?;
            let exists = target_path.exists();
            eprintln!(
                "[LIVE {agent_id} {label}] attention_id={} status={:?} file_exists={} reply={:?}",
                res.item.id,
                res.item.status,
                exists,
                out.full_text.chars().take(120).collect::<String>()
            );
            assert_eq!(
                exists, expect_exists,
                "REAL CLI `{agent_id}` ({label}): expected file_exists={expect_exists}, got {exists}"
            );
        }
    }

    // 7th CLI: `pi --mode rpc` honest capability verification!
    let pi_bin = find_real_cli("pi").ok_or("real CLI binary `pi` not installed")?;
    eprintln!("\n=== LIVE CLI RPC PROBE: pi ({}) ===", pi_bin.display());
    llm_state.tool_called.store(false, Ordering::SeqCst);
    *llm_state.agent.lock().unwrap_or_else(|e| e.into_inner()) = "pi".to_owned();
    llm_state
        .seen_tools
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    let (ctx_pi, _cancel_pi) = h.ctx("pi", PermissionMode::ReadOnly);
    let req_pi = AdapterRunRequest {
        agent_id: "pi".to_owned(),
        model: Some("gpt-4o-mini".to_owned()),
        reasoning_effort: None,
        prompt: "List workspace files read-only".to_owned(),
        system_context: None,
        resume_session_id: None,
        isolation_mode: IsolationMode::ReadOnly,
        cwd: h.cwd.clone(),
        role_label: "LiveProbe".to_owned(),
        binding_override: Some(AgentBinding::LegatoGateway {
            target_id: "p_oai".to_owned(),
            default_model: Some("gpt-4o-mini".to_owned()),
        }),
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx_pi, _rx_pi) = mpsc::unbounded_channel();
    let out_pi = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run_bidirectional(
            &pi_bin,
            CliDialect::GenericAcp,
            Some(&gw.runtime),
            &req_pi,
            &ctx_pi,
            &tx_pi,
            None,
        ),
    )
    .await
    .map_err(|_| "timeout running real CLI `pi`")??;
    let pi_tools = llm_state
        .seen_tools
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    eprintln!(
        "[LIVE pi ReadOnly] reply={:?} advertised_tools={:?}",
        out_pi.full_text, pi_tools
    );
    assert!(out_pi.full_text.contains("Pi live RPC streaming ok"));
    assert!(
        !pi_tools
            .iter()
            .any(|t| matches!(t.as_str(), "write" | "edit" | "bash")),
        "Pi ReadOnly mode must NOT expose mutating tools, saw: {pi_tools:?}"
    );

    gw.shutdown().await;
    srv_task.abort();

    // Final ZERO-MUTATION SHA-256 check across ALL real global CLI config dirs + Magpie!
    for (name, dir) in &guarded_dirs {
        let after = sha256_dir_snapshot(dir)?;
        eprintln!("[ISO AFTER ] {name:10} {:?} => {:?}", dir, after);
        assert_eq!(
            before_hashes.get(name),
            Some(&after),
            "GLOBAL CONFIG MUTATED for `{name}` at {}!",
            dir.display()
        );
    }
    eprintln!("\nALL 7 REAL CLIS VERIFIED WITH ZERO GLOBAL CONFIG MUTATION!");
    Ok(())
}

#[tokio::test]
async fn phase3_policy_inbox_grant_is_scoped_and_revocable()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let h = TestBridgeHarness::new("claude")?;
    let home = h._dir.path();
    let daemon = crate::start_server(crate::DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("test.sock"),
        db_path: home.join("test.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: std::time::Duration::ZERO,
    })
    .await?;
    let client = legato_client::DaemonClient::connect(&daemon.socket_path).await?;
    let (mut ctx, _cancel) = h.ctx("claude", PermissionMode::Ask);
    ctx.attention = Arc::clone(&daemon.state.attention);
    let cwd = h.cwd.join("nested");
    std::fs::create_dir(&cwd)?;
    let evidence =
        json!({"tool_name":"Bash", "input":{"command":"cargo test -p first", "cwd":cwd}});
    let ask = |ctx: BridgeAttentionContext, evidence: serde_json::Value| async move {
        let (decision, ack) = request_attention_decision(
            &ctx,
            AttentionKind::Permission,
            "command".into(),
            "approve?".into(),
            String::new(),
            evidence.to_string(),
            vec![],
            false,
            None,
        )
        .await?;
        let _ = ack.send(Ok(NoteDeliveryMode::None));
        Ok::<_, RpcError>(decision.action)
    };
    let mut events = daemon.state.events_tx.subscribe();
    let mut resolve = async |action: AttentionDecisionAction| {
        loop {
            if let (_, PushEvent::AttentionChanged(item)) = events.recv().await?
                && item.status == AttentionStatus::Pending
                && item.kind == AttentionKind::Permission
            {
                let result = client
                    .raw_call(
                        "attention.resolve",
                        json!({
                            "item_id": item.id, "expected_version": item.version,
                            "client_request_id": Uuid::new_v4().to_string(), "action": action
                        }),
                    )
                    .await?;
                assert_eq!(result["item"]["status"], "resolved");
                return Ok::<_, Box<dyn std::error::Error>>(());
            }
        }
    };
    let deadline = std::time::Duration::from_secs(5);
    let pending = tokio::spawn(ask(ctx.clone(), evidence));
    tokio::time::timeout(deadline, resolve(AttentionDecisionAction::AllowSimilar)).await??;
    assert_eq!(pending.await??, AttentionDecisionAction::Allow);
    let grants = client
        .raw_call(
            "policy.list_session_grants",
            json!({"thread_id":h.thread_id}),
        )
        .await?;
    assert_eq!(grants["rules"].as_array().map(Vec::len), Some(1));
    let grant = &grants["rules"][0];
    assert_eq!(grant["target"]["cwd_glob"], json!(cwd.canonicalize()?));
    assert_eq!(grant["target"]["harness_id"], "claude");
    assert_eq!(grant["origin"], "session_allow_similar");
    let next = json!({"tool_name":"Bash", "input":{"command":"cargo test -p second", "cwd":cwd}});
    assert_eq!(
        tokio::time::timeout(deadline, ask(ctx.clone(), next.clone())).await??,
        AttentionDecisionAction::Allow
    );
    let mut different = ctx.clone();
    different.agent_id = "codex".into();
    for (context, request) in [
        (different, next.clone()),
        (ctx.clone(), json!({"command":"cargo test", "cwd":h.cwd})),
    ] {
        let pending = tokio::spawn(ask(context, request));
        tokio::time::timeout(deadline, resolve(AttentionDecisionAction::Deny)).await??;
        assert_eq!(pending.await??, AttentionDecisionAction::Deny);
    }
    assert_eq!(
        client
            .raw_call("policy.revoke", json!({"rule_id":grant["id"]}))
            .await?["deleted"],
        true
    );
    let pending = tokio::spawn(ask(ctx, next));
    tokio::time::timeout(deadline, resolve(AttentionDecisionAction::Deny)).await??;
    assert_eq!(pending.await??, AttentionDecisionAction::Deny);
    assert!(h.store.list_session_grants(&h.thread_id)?.is_empty());
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn explicit_patch_grants_must_cover_the_whole_request()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let h = TestBridgeHarness::new("codex")?;
    let (ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
    let grant = |pattern: &str| -> Result<(), Box<dyn std::error::Error>> {
        h.store.upsert_policy_rule(&serde_json::from_value(json!({
            "name": "allow", "effect": "allow", "scope": {"kind":"run", "run_id":h.run_id},
            "target": {"kind":"patch_path", "path_glob":pattern}
        }))?)?;
        Ok(())
    };
    grant("docs/**")?;
    let request = permission::Request::new(
        &ctx,
        r#"{"fileChanges":{"docs/readme":{"movePath":"src/readme"}}}"#,
        None,
    )?;
    assert!(request.immediate_decision(&ctx).is_none());
    grant("src/**")?;
    assert_eq!(
        request.immediate_decision(&ctx).map(|d| d.action),
        Some(AttentionDecisionAction::Allow)
    );
    Ok(())
}

#[tokio::test]
async fn phase3_policy_blocks_auto_approval_and_edited_commands()
-> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    let h = TestBridgeHarness::new("codex")?;
    let (ctx, _cancel) = h.ctx("codex", PermissionMode::Smart);
    for target in [
        json!({"kind":"command_exec", "command_pattern":"git status*"}),
        json!({"kind":"patch_path", "path_glob":"protected/*"}),
    ] {
        let rule = h.store.upsert_policy_rule(&serde_json::from_value(json!({
            "name": "deny", "effect": "deny", "scope": {"kind":"run", "run_id":h.run_id},
            "target": target
        }))?)?;
        assert!(!h.store.revoke_session_grant(&rule.id)?);
    }
    for evidence in [
        json!({"params":{"command":["git", "status"]}}),
        json!({"toolCall":{"rawInput":{"command":"git status"}}}),
        json!({"input":{"file_path":h.cwd.join("protected/token")}}),
        json!({"params":{"fileChanges":{"protected/data":{}}}}),
        json!({"params":{"cwd":"protected", "fileChanges":{"data":{}}}}),
    ] {
        let (decision, _) = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            request_with_defaults(
                &ctx,
                AttentionKind::Permission,
                String::new(),
                String::new(),
                String::new(),
                evidence.to_string(),
                vec![],
                false,
                None,
                Some(permission::Defaults {
                    root: &h.cwd,
                    auto_allow: true,
                    read_only: false,
                }),
            ),
        )
        .await??;
        assert_eq!(decision.action, AttentionDecisionAction::Deny);
    }
    let request = permission::Request::new(&ctx, r#"{"command":"echo ok"}"#, None)?;
    let mut edited =
        serde_json::from_value(json!({"action":"allow_similar", "command_override":"git status"}))?;
    request.authorize(&ctx, &mut edited)?;
    assert_eq!(edited.action, AttentionDecisionAction::Deny);
    assert!(edited.command_override.is_none());
    assert!(h.store.list_session_grants(&h.thread_id)?.is_empty());
    Ok(())
}

#[tokio::test]
async fn phase3_policy_strict_launch_and_command_recheck() -> Result<(), Box<dyn std::error::Error>>
{
    use legato_protocol::{RunStartParams, RunStartResult};
    use serde_json::json;
    let dir = tempdir()?;
    let home = dir.path();
    let daemon = crate::start_server(crate::DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("test.sock"),
        db_path: home.join("test.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: std::time::Duration::ZERO,
    })
    .await?;
    let client = legato_client::DaemonClient::connect(&daemon.socket_path).await?;
    let store = &daemon.state.store;
    let root = home.join("workspace");
    std::fs::create_dir(&root)?;
    let ws = store.create_workspace(
        "Workflow",
        &root.to_string_lossy(),
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(&ws.id, None, "Workflow", WorkspaceMode::Engineering)?;
    let yaml = r#"
name: Policy check
isolation: direct_snapshot
nodes:
  - id: verify
    kind: command
    command: touch executed
"#;
    let start = RunStartParams {
        thread_id: thread.id.clone(),
        prompt: "Run the verification command".into(),
        shape: RunShape::Dag,
        isolation_mode: IsolationMode::DirectSnapshot,
        workflow_yaml: Some(yaml.into()),
        ..Default::default()
    };
    let target = json!({"kind":"command_exec", "command_pattern":"touch executed"});
    client
        .raw_call(
            "policy.upsert",
            json!({
                "name": "require approval", "scope": {"kind":"workspace", "workspace_id":ws.id},
                "effect": "ask", "target": target
            }),
        )
        .await?;
    store.set_workspace_strict_workflow_safety(&ws.id, true)?;
    let refused = daemon
        .state
        .run_engine
        .start_with_first_message(start.clone())
        .await
        .err()
        .ok_or("strict launch accepted")?;
    assert_eq!(refused.code, legato_protocol::ErrorCode::WorkflowInvalid);
    assert!(store.list_runs(&thread.id)?.is_empty());
    store.set_workspace_strict_workflow_safety(&ws.id, false)?;
    // A new denial while waiting overrides the user's approval. On the next
    // run that run-scoped denial has expired and approval must really execute.
    for deny in [true, false] {
        let mut events = daemon.state.events_tx.subscribe();
        let run: RunStartResult = client.call("run.start", &start).await?;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let mut prompted = false;
            loop {
                match events.recv().await?.1 {
                    PushEvent::AttentionChanged(item)
                        if item.kind == AttentionKind::Permission
                            && item.status == AttentionStatus::Pending =>
                    {
                        assert_eq!(item.run_id.as_deref(), Some(run.run.id.as_str()));
                        assert!(!root.join("executed").exists());
                        prompted = true;
                        if deny {
                            client.raw_call("policy.upsert", json!({
                                "name": "new denial", "scope": {"kind":"run", "run_id":run.run.id},
                                "effect": "deny", "target": target
                            })).await?;
                        }
                        client.raw_call("attention.resolve", json!({
                            "item_id": item.id, "expected_version": item.version,
                            "client_request_id": Uuid::new_v4().to_string(), "action": "allow"
                        })).await?;
                    }
                    PushEvent::RunUpdated(done)
                        if done.id == run.run.id && done.status.is_terminal() =>
                    {
                        assert!(prompted);
                        assert_eq!(
                            done.status,
                            if deny {
                                RunStatus::Failed
                            } else {
                                RunStatus::Succeeded
                            }
                        );
                        break;
                    }
                    _ => {}
                }
            }
            Ok::<_, Box<dyn std::error::Error>>(())
        })
        .await??;
        assert_eq!(root.join("executed").exists(), !deny);
    }
    daemon.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn native_session_recovery_uses_node_id_and_persists_fallback_before_turn_completion()
-> Result<(), Box<dyn std::error::Error>> {
    use crate::execution::context_spine::{
        ContextSpineInput, NativeSessionSource, prepare_agent_attempt_context,
    };
    use legato_protocol::{BindingScopeKind, HandoffMode, MessageRole};

    let h = TestBridgeHarness::new("codex")?;
    let (mut ctx, _cancel) = h.ctx("codex", PermissionMode::Ask);
    let node = h.store.update_run_node(
        &h.node_id,
        NodeStatus::Running,
        None,
        None,
        None,
        None,
        None,
    )?;
    ctx.native_session_epoch = Some(node.attempt_epoch);
    let cwd = h.cwd.display().to_string();
    h.store.append_message(
        &h.thread_id,
        None,
        None,
        MessageRole::Assistant,
        Some("codex"),
        "prior turn",
    )?;
    h.store
        .upsert_native_binding(&h.thread_id, "codex", "other-turn", &cwd, "{}")?;
    let prepare = |scope, source| {
        prepare_agent_attempt_context(
            &h.store,
            ContextSpineInput {
                run_id: &h.run_id,
                thread_id: &h.thread_id,
                workspace_id: &h.ws_id,
                target_agent_id: "codex",
                target_slot_key: ctx.slot_key.as_deref(),
                binding_scope_kind: scope,
                binding_scope_id: if scope == BindingScopeKind::Main {
                    ""
                } else {
                    &h.node_id
                },
                cwd: &h.cwd,
                prompt: "continue",
                references: &[],
                excluded_memory_ids: &[],
            },
            source,
        )
    };
    let main = BindingScopeKind::Main;
    let resume = || NativeSessionSource::InterruptedNode(&h.node_id);
    assert_eq!(
        prepare(main, NativeSessionSource::Scoped)?
            .resume_session_id
            .as_deref(),
        Some("other-turn")
    );
    assert_eq!(prepare(main, resume())?.resume_session_id, None);
    ctx.checkpoint_native_session(&h.cwd, "interrupted").await?;
    for scope in [main, BindingScopeKind::Compare, BindingScopeKind::Workflow] {
        let prepared = prepare(scope, resume())?;
        assert_eq!(prepared.receipt.mode, HandoffMode::HotResume);
        assert_eq!(prepared.resume_session_id.as_deref(), Some("interrupted"));
    }
    assert_eq!(
        prepare(main, NativeSessionSource::Fresh)?.resume_session_id,
        None
    );

    let mock = h.write_mock_script(
        "mock_stale_session.py",
        r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get('method')
    if method == 'initialized': continue
    reply = {'jsonrpc':'2.0', 'id':msg['id']}
    if method == 'initialize': reply['result'] = {'userAgent':'mock'}
    elif method == 'thread/resume':
        assert msg['params']['threadId'] == 'interrupted'
        reply['error'] = {'code':-1, 'message':'missing session'}
    elif method == 'thread/start':
        assert msg['id'] == 3
        reply['result'] = {'thread':{'id':'replacement'}}
    elif method == 'turn/start':
        reply['error'] = {'code':-1, 'message':'interrupted before output'}
    print(json.dumps(reply), flush=True)
    if method == 'turn/start': break
"#,
    )?;
    let req = AdapterRunRequest {
        agent_id: "codex".to_owned(),
        model: None,
        reasoning_effort: None,
        prompt: "continue".to_owned(),
        system_context: None,
        resume_session_id: prepare(main, resume())?.resume_session_id,
        isolation_mode: IsolationMode::DirectSnapshot,
        cwd: h.cwd.clone(),
        role_label: "Test".to_owned(),
        binding_override: None,
        attention_ctx: None,
        mcp_injection: None,
        native_permission: None,
        disable_claude_auto_memory: false,
    };
    let (tx, _rx) = mpsc::unbounded_channel();
    let outcome = run_bidirectional(&mock, CliDialect::Codex, None, &req, &ctx, &tx, None).await;
    assert!(matches!(outcome, Err(err) if err.detail.contains("interrupted before output")));
    assert_eq!(
        h.store.run_node_native_session(&node.id)?.as_deref(),
        Some("replacement")
    );
    assert_eq!(
        h.store
            .get_native_session_id(&h.thread_id, "codex")?
            .as_deref(),
        Some("other-turn")
    );
    Ok(())
}
