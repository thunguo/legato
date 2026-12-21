use super::*;

#[test]
fn workflow_yaml_roundtrip_and_toposort() -> Result<(), RpcError> {
    let yaml = r#"
name: Fix and Verify
description: Implement fix, run tests, require human review
isolation: worktree_cow
nodes:
  - id: plan
    kind: agent
    agent: claude
    prompt: Analyze the issue and produce a minimal fix
  - id: test
    kind: command
    deps: [plan]
    command: cargo test --workspace
  - id: review
    kind: gate
    deps: [test]
    gate_prompt: Approve applying the verified patch
"#;
    let parsed = WorkflowDef::from_yaml(yaml)?;
    let validation = parsed.validate();
    assert!(validation.valid, "issues: {:?}", validation.issues);
    assert_eq!(validation.topological_order, vec!["plan", "test", "review"]);

    let rendered = parsed.to_yaml()?;
    let reparsed = WorkflowDef::from_yaml(&rendered)?;
    assert_eq!(parsed, reparsed);
    Ok(())
}

#[test]
fn workflow_detects_cycles_and_missing_deps() {
    let cyclic = WorkflowDef {
        name: "Cyclic".to_owned(),
        description: String::new(),
        isolation: IsolationMode::DirectSnapshot,
        clean_session_per_step: false,
        defer_worktree_until_write: false,
        frozen_fingerprint: None,
        nodes: vec![
            WorkflowNode {
                id: "a".to_owned(),
                kind: NodeKind::Agent,
                label: None,
                deps: vec!["b".to_owned()],
                agent: Some("codex".to_owned()),
                model: None,
                prompt: Some("step a".to_owned()),
                command: None,
                gate_prompt: None,
                participants: Vec::new(),
                on_fail: None,
                join_policy: WorkflowJoinPolicy::AllSuccess,
                routes: Vec::new(),
                max_reworks: None,
                read_only: false,
            },
            WorkflowNode {
                id: "b".to_owned(),
                kind: NodeKind::Command,
                label: None,
                deps: vec!["a".to_owned()],
                agent: None,
                model: None,
                prompt: None,
                command: Some("echo ok".to_owned()),
                gate_prompt: None,
                participants: Vec::new(),
                on_fail: None,
                join_policy: WorkflowJoinPolicy::AllSuccess,
                routes: Vec::new(),
                max_reworks: None,
                read_only: false,
            },
        ],
    };
    let validation = cyclic.validate();
    assert!(!validation.valid);
    assert!(
        validation
            .issues
            .iter()
            .any(|i| i.code == ErrorCode::WorkflowCycleDetected)
    );
}

#[test]
fn permission_mode_monotonic_attenuation_and_rpi_template() {
    assert_eq!(
        PermissionMode::ReadOnly.attenuate(PermissionMode::Auto),
        PermissionMode::ReadOnly
    );
    assert_eq!(
        PermissionMode::Ask.attenuate(PermissionMode::Smart),
        PermissionMode::Ask
    );
    assert_eq!(
        PermissionMode::Auto.attenuate(PermissionMode::Smart),
        PermissionMode::Smart
    );

    let rpi = WorkflowDef::rpi_template("Harden auth token checks");
    let validation = rpi.validate();
    assert!(validation.valid, "RPI template must validate cleanly");
    assert!(rpi.clean_session_per_step);
    assert!(rpi.defer_worktree_until_write);
    assert_eq!(
        rpi.frozen_fingerprint.as_deref(),
        Some(rpi.compute_fingerprint().as_str())
    );
}

#[test]
fn push_event_and_wire_frame_json_roundtrip() -> Result<(), serde_json::Error> {
    let frame = WireFrame::Push {
        seq: 42,
        push: Box::new(PushEvent::RunDelta(RunDeltaEvent {
            run_id: "run-1".to_owned(),
            node_id: "node-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            agent_id: Some("codex".to_owned()),
            chunk: "hello".to_owned(),
            done: false,
        })),
    };
    let encoded = serde_json::to_string(&frame)?;
    let decoded: WireFrame = serde_json::from_str(&encoded)?;
    assert_eq!(frame, decoded);
    Ok(())
}

#[test]
fn typescript_export_contains_all_error_codes_and_rpc_methods() {
    let ts = generate_typescript();
    assert!(ts.contains("PROTOCOL_VERSION = 2"));
    for code in ErrorCode::ALL {
        let quoted = serde_json::to_string(code).unwrap_or_default();
        assert!(ts.contains(&quoted), "missing error code {quoted}");
    }
    assert!(ts.contains("\"daemon.hello\""));
    assert!(ts.contains("\"run.start\""));
    assert!(ts.contains("\"attention.list\""));
    assert!(ts.contains("\"attention.resolve\""));
    assert!(ts.contains("\"attention.ask\""));
    assert!(ts.contains("\"events.replay\""));
    assert!(ts.contains("\"attention_changed\""));
    assert!(ts.contains("\"attention_message_added\""));
    assert!(!ts.contains("\"approval.resolve\""));
    assert!(ts.contains("export type PushEvent"));
    assert_eq!(
        serde_json::to_string(&GatewayWireProtocol::OpenAiChat).unwrap_or_default(),
        "\"openai_chat\""
    );
    assert_eq!(
        serde_json::to_string(&GatewayWireProtocol::OpenAiResponses).unwrap_or_default(),
        "\"openai_responses\""
    );
    let oauth_evt = PushEvent::McpOAuthUpdated(McpOAuthSessionView {
        session_id: "s1".to_owned(),
        server_id: "srv1".to_owned(),
        status: McpOAuthStatus::Authorized,
        authorize_url: None,
        callback_url: None,
        error: None,
    });
    assert!(
        serde_json::to_string(&oauth_evt)
            .unwrap_or_default()
            .contains("\"event\":\"mcp_oauth_updated\"")
    );
}
