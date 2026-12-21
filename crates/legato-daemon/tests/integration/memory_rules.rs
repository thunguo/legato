use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::{DaemonConfig, start_server};
use legato_protocol::{
    AgentSelection, HandoffMode, IsolationMode, PushEvent, RunShape, RunStartParams,
    RunStartResult, Thread, ThreadCreateParams, Workspace, WorkspaceCreateParams, WorkspaceMode,
};
use tempfile::tempdir;

use super::common::{make_test_agent_info, test_config, wait_run_succeeded};

#[tokio::test]
async fn memory_p0_workspace_isolation_all_seven_harnesses_undo_and_hot_resume_delta()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex};

    use legato_daemon::test_support::{
        AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture,
    };
    use legato_protocol::{
        AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, MemoryDeleteParams,
        MemoryDeleteResult, MemoryItem, MemoryKind, MemoryListParams, MemoryListResult,
        MemoryPreviewInjectionParams, MemoryPreviewInjectionResult, MemoryResolveSuggestionParams,
        MemoryRevisionsParams, MemoryRevisionsResult, MemoryScope, MemorySource, MemoryState,
        MemoryStorage, MemoryUndoParams, MemoryUndoResult, MemoryUpsertParams, RpcError,
    };

    #[derive(Debug, Clone)]
    struct CapturedCall {
        agent_id: String,
        resume_session_id: Option<String>,
        system_context: Option<String>,
    }

    #[derive(Debug)]
    struct ContextCaptureAdapter {
        info: AgentInfo,
        calls: Arc<Mutex<Vec<CapturedCall>>>,
    }

    impl AgentAdapter for ContextCaptureAdapter {
        fn id(&self) -> &str {
            &self.info.id
        }

        fn info(&self) -> AgentInfo {
            self.info.clone()
        }

        fn run_streaming(
            &self,
            req: AdapterRunRequest,
            chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
            let agent_id = self.info.id.clone();
            let calls = Arc::clone(&self.calls);
            Box::pin(async move {
                if req.role_label == "LegatoHiddenSummary" {
                    let payload = serde_json::json!({
                        "headline": format!("{agent_id} ok"),
                        "summary": format!("summary by {agent_id}"),
                        "outcome": "succeeded",
                        "next_steps": []
                    })
                    .to_string();
                    return Ok(AdapterRunOutput {
                        full_text: payload,
                        native_session_id: None,
                        tokens_in: 4,
                        tokens_out: 4,
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    });
                }
                if let Ok(mut guard) = calls.lock() {
                    guard.push(CapturedCall {
                        agent_id: agent_id.clone(),
                        resume_session_id: req.resume_session_id.clone(),
                        system_context: req.system_context.clone(),
                    });
                }
                let reply = format!("ack:{agent_id}");
                let _ = chunk_tx.send(reply.clone());
                Ok(AdapterRunOutput {
                    full_text: reply,
                    native_session_id: Some(format!("sid_{agent_id}")),
                    tokens_in: 12,
                    tokens_out: 6,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                })
            })
        }
    }

    let dir = tempdir()?;
    let ws_a_dir = dir.path().join("ws_alpha");
    let ws_b_dir = dir.path().join("ws_beta");
    std::fs::create_dir_all(&ws_a_dir)?;
    std::fs::create_dir_all(&ws_b_dir)?;

    let handle = start_server(test_config(dir.path(), None)).await?;

    let captured = Arc::new(Mutex::new(Vec::<CapturedCall>::new()));
    let seven_harnesses = ["claude", "codex", "agy", "kimi", "opencode", "pi", "dsh"];
    for agent_id in seven_harnesses {
        handle
            .state
            .agents
            .register_custom(Arc::new(ContextCaptureAdapter {
                info: AgentInfo {
                    id: agent_id.to_owned(),
                    display_name: agent_id.to_owned(),
                    binary_name: agent_id.to_owned(),
                    availability: AgentAvailability::Ready,
                    version: Some("mock-1.0".to_owned()),
                    auth_source: Some("official".to_owned()),
                    default_model: Some("default".to_owned()),
                    models: vec!["default".to_owned()],
                    model_catalog: Vec::new(),
                    reasoning_efforts: Vec::new(),
                    auth_methods: Vec::new(),
                    active_binding: Some(AgentBinding::NativeOfficial),
                    capabilities: AgentCapabilities {
                        streaming: true,
                        native_session_resume: true,
                        tool_permissions: true,
                        structured_diff: true,
                        vision: false,
                        cost_reporting: false,
                        ..Default::default()
                    },
                    permission_schema: Default::default(),
                    install_hint: None,
                    login_hint: None,
                    diagnostics: None,
                },
                calls: Arc::clone(&captured),
            }));
    }

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws_a: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Alpha".to_owned(),
                root_path: ws_a_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let ws_b: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Beta".to_owned(),
                root_path: ws_b_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;

    // Create Personal rule, Workspace A rule, Workspace B rule (strictly isolated!)
    let personal_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Personal,
                workspace_id: None,
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "PERSONAL_RULE_TOKEN_9001: Always answer concisely in Chinese"
                    .to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    let alpha_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "ALPHA_RULE_TOKEN_9002: Use pnpm instead of npm".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    let _beta_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_b.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "BETA_SECRET_RULE_9003: Use cargo nextest only".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;

    // Insert a Suggested memory in Workspace A -> MUST NOT be injected until accepted!
    let suggested = handle
        .state
        .store
        .create_suggested_memory(
            MemoryScope::Workspace,
            Some(&ws_a.id),
            MemoryKind::Rule,
            "UNACCEPTED_SUGGESTION_9004: Never inject before click",
            MemorySource::AgentSuggested {
                agent_id: "claude".to_owned(),
                run_id: "run_prev".to_owned(),
                thread_id: "thr_prev".to_owned(),
            },
            Some("run_prev"),
        )?
        .ok_or("expected suggested item")?;
    assert_eq!(suggested.state, MemoryState::Suggested);

    // Verify ALL 7 Harnesses receive Personal + Alpha rules, NEVER Beta, NEVER unaccepted suggestion!
    for agent_id in seven_harnesses {
        let thr: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    title_is_placeholder: false,
                    workspace_id: ws_a.id.clone(),
                    project_id: None,
                    title: format!("Inject test {agent_id}"),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let started: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    title_input: None,
                    thread_id: thr.id.clone(),
                    prompt: "Check workspace setup".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: agent_id.to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    native_permission: None,
                    smart_risk_assist: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                    ..Default::default()
                },
            )
            .await?;
        let evs = wait_run_succeeded(&mut events, &started.run.id).await;
        let receipt = evs
            .iter()
            .find_map(|e| match e {
                PushEvent::HandoffPrepared(h) if h.run_id == started.run.id => Some(h),
                _ => None,
            })
            .ok_or("missing HandoffPrepared")?;
        assert!(receipt.memory_ids.contains(&personal_rule.id));
        assert!(receipt.memory_ids.contains(&alpha_rule.id));
        assert!(!receipt.memory_ids.contains(&suggested.id));

        let last_call = captured
            .lock()
            .map_err(|_| "mutex poisoned")?
            .iter()
            .rev()
            .find(|c| c.agent_id == agent_id)
            .cloned()
            .ok_or("missing captured call")?;
        let ctx = last_call.system_context.unwrap_or_default();
        assert!(
            ctx.contains("PERSONAL_RULE_TOKEN_9001"),
            "harness {agent_id} missing personal rule: {ctx}"
        );
        assert!(
            ctx.contains("ALPHA_RULE_TOKEN_9002"),
            "harness {agent_id} missing workspace A rule: {ctx}"
        );
        assert!(
            !ctx.contains("BETA_SECRET_RULE_9003"),
            "harness {agent_id} leaked workspace B rule!"
        );
        assert!(
            !ctx.contains("UNACCEPTED_SUGGESTION_9004"),
            "harness {agent_id} injected unaccepted suggestion!"
        );
    }

    // Verify Workspace B run gets Personal + Beta ONLY, NEVER Alpha!
    let thr_b: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_b.id.clone(),
                project_id: None,
                title: "Beta isolation test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let run_b: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_b.id.clone(),
                prompt: "Run tests".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &run_b.run.id).await;
    let beta_ctx = captured
        .lock()
        .map_err(|_| "mutex poisoned")?
        .last()
        .and_then(|c| c.system_context.clone())
        .unwrap_or_default();
    assert!(beta_ctx.contains("PERSONAL_RULE_TOKEN_9001"));
    assert!(beta_ctx.contains("BETA_SECRET_RULE_9003"));
    assert!(!beta_ctx.contains("ALPHA_RULE_TOKEN_9002"));

    // Verify HotResume delta injection (B5): mid-thread add rule -> next HotResume turn gets delta!
    let thr_hot: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_a.id.clone(),
                project_id: None,
                title: "Hot resume delta test".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let turn1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_hot.id.clone(),
                prompt: "Turn 1".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &turn1.run.id).await;

    // Add a brand-new rule mid-thread while session is hot!
    let mid_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "HOT_RESUME_DELTA_RULE_9005: Do not touch runtime/".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;

    // Turn 2 (same agent -> HotResume): MUST receive delta system_context!
    let turn2: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_hot.id.clone(),
                prompt: "Turn 2".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let evs_t2 = wait_run_succeeded(&mut events, &turn2.run.id).await;
    assert!(evs_t2.iter().any(|e| matches!(
        e,
        PushEvent::HandoffPrepared(h) if h.run_id == turn2.run.id && h.mode == HandoffMode::HotResume
    )));
    let call_t2 = captured
        .lock()
        .map_err(|_| "mutex poisoned")?
        .last()
        .cloned()
        .ok_or("missing turn 2 call")?;
    assert_eq!(call_t2.resume_session_id.as_deref(), Some("sid_claude"));
    let delta_ctx = call_t2.system_context.unwrap_or_default();
    assert!(
        delta_ctx.contains("HOT_RESUME_DELTA_RULE_9005"),
        "HotResume turn 2 missing mid-thread delta rule: {delta_ctx}"
    );

    // Turn 3 with NO changes -> zero-overhead HotResume (system_context == None)!
    let turn3: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_hot.id.clone(),
                prompt: "Turn 3".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &turn3.run.id).await;
    let call_t3 = captured
        .lock()
        .map_err(|_| "mutex poisoned")?
        .last()
        .cloned()
        .ok_or("missing turn 3 call")?;
    assert!(
        call_t3.system_context.is_none(),
        "unchanged HotResume turn should send zero system_context overhead"
    );

    // Verify edit + undo rollback, delete + undo restore, revisions, preview_injection & resolve_suggestion RPCs
    let edited: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: Some(mid_rule.id.clone()),
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "EDITED_CONTENT_9006".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(edited.content_md, "EDITED_CONTENT_9006");

    let revs: MemoryRevisionsResult = client
        .call(
            "memory.revisions",
            &MemoryRevisionsParams {
                memory_id: mid_rule.id.clone(),
            },
        )
        .await?;
    assert_eq!(revs.revisions.len(), 2);

    let undone_edit: MemoryUndoResult = client
        .call(
            "memory.undo",
            &MemoryUndoParams {
                id: mid_rule.id.clone(),
            },
        )
        .await?;
    assert!(!undone_edit.restored_from_archive);
    assert!(
        undone_edit
            .item
            .content_md
            .contains("HOT_RESUME_DELTA_RULE_9005")
    );

    let del: MemoryDeleteResult = client
        .call(
            "memory.delete",
            &MemoryDeleteParams {
                id: mid_rule.id.clone(),
            },
        )
        .await?;
    assert!(del.deleted);

    let restored: MemoryUndoResult = client
        .call(
            "memory.undo",
            &MemoryUndoParams {
                id: mid_rule.id.clone(),
            },
        )
        .await?;
    assert!(restored.restored_from_archive);
    assert_eq!(restored.item.state, MemoryState::Active);

    // Accept suggestion -> now appears in preview_injection!
    let accepted: MemoryItem = client
        .call(
            "memory.resolve_suggestion",
            &MemoryResolveSuggestionParams {
                id: suggested.id.clone(),
                accept: true,
                scope: None,
                workspace_id: None,
                kind: None,
                storage: None,
                content_md: None,
                replace_memory_id: None,
            },
        )
        .await?;
    assert_eq!(accepted.state, MemoryState::Active);

    let preview: MemoryPreviewInjectionResult = client
        .call(
            "memory.preview_injection",
            &MemoryPreviewInjectionParams {
                thread_id: Some(thr_hot.id.clone()),
                workspace_id: None,
                agent_id: Some("claude".to_owned()),
                prompt: "Check setup".to_owned(),
                excluded_memory_ids: vec![alpha_rule.id.clone()],
            },
        )
        .await?;
    assert!(preview.rules.iter().any(|r| r.id == accepted.id));
    assert!(!preview.rules.iter().any(|r| r.id == alpha_rule.id));

    let listed: MemoryListResult = client
        .call(
            "memory.list",
            &MemoryListParams {
                scope: Some(MemoryScope::Workspace),
                workspace_id: Some(ws_a.id.clone()),
                kind: None,
                state: Some(MemoryState::Active),
                query: Some("pnpm".to_owned()),
            },
        )
        .await?;
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].id, alpha_rule.id);

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn memory_p1_agents_md_sync_watcher_dual_docs_budget_and_import_scan()
-> Result<(), Box<dyn std::error::Error>> {
    use std::sync::{Arc, Mutex};

    use legato_daemon::test_support::{
        AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture,
    };
    use legato_daemon::test_support::{LEGATO_BLOCK_BEGIN_LINE, LEGATO_BLOCK_END_LINE};
    use legato_protocol::{
        AgentAvailability, AgentBinding, AgentCapabilities, AgentInfo, MemoryImportApplyItem,
        MemoryImportApplyParams, MemoryImportApplyResult, MemoryImportScanParams,
        MemoryImportScanResult, MemoryItem, MemoryKind, MemoryListParams, MemoryListResult,
        MemoryPreviewInjectionParams, MemoryPreviewInjectionResult, MemoryScope, MemoryState,
        MemoryStorage, MemoryUpsertParams, RpcError,
    };

    type CapturedCtxLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

    #[derive(Debug)]
    struct CaptureCtx {
        info: AgentInfo,
        last_ctx: CapturedCtxLog,
    }

    impl AgentAdapter for CaptureCtx {
        fn id(&self) -> &str {
            &self.info.id
        }
        fn info(&self) -> AgentInfo {
            self.info.clone()
        }
        fn run_streaming(
            &self,
            req: AdapterRunRequest,
            chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
            let id = self.info.id.clone();
            let store = Arc::clone(&self.last_ctx);
            Box::pin(async move {
                if req.role_label == "LegatoHiddenSummary" {
                    return Ok(AdapterRunOutput {
                        full_text: r#"{"headline":"ok","summary":"ok","outcome":"succeeded","next_steps":[]}"#.to_owned(),
                        native_session_id: None,
                        tokens_in: 2,
                        tokens_out: 2,
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    });
                }
                if let Ok(mut g) = store.lock() {
                    g.push((id.clone(), req.system_context.clone()));
                }
                let _ = chunk_tx.send("done".to_owned());
                Ok(AdapterRunOutput {
                    full_text: "done".to_owned(),
                    native_session_id: Some(format!("s_{id}")),
                    tokens_in: 5,
                    tokens_out: 5,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                })
            })
        }
    }

    let dir = tempdir()?;
    let ws_dir = dir.path().join("repo_p1");
    std::fs::create_dir_all(ws_dir.join(".cursor/rules"))?;
    let agents_header = "# Hand-Written Repo Guide\n\nKeep this header byte-for-byte intact!\n";
    std::fs::write(ws_dir.join("AGENTS.md"), agents_header)?;
    std::fs::write(
        ws_dir.join("CLAUDE.md"),
        "# Claude Notes\n- CLAUDE_DOC_SENTINEL_777: Keep modules small\n",
    )?;
    std::fs::write(
        ws_dir.join(".cursor/rules/style.mdc"),
        "---\ndescription: Style\n---\n- CURSOR_IMPORT_SENTINEL_888: Always format SQL\n",
    )?;

    let handle = start_server(test_config(dir.path(), None)).await?;
    let captured = Arc::new(Mutex::new(Vec::<(String, Option<String>)>::new()));
    for id in ["claude", "codex"] {
        handle.state.agents.register_custom(Arc::new(CaptureCtx {
            info: AgentInfo {
                id: id.to_owned(),
                display_name: id.to_owned(),
                binary_name: id.to_owned(),
                availability: AgentAvailability::Ready,
                version: Some("1.0".to_owned()),
                auth_source: Some("official".to_owned()),
                default_model: Some("default".to_owned()),
                models: vec!["default".to_owned()],
                model_catalog: Vec::new(),
                reasoning_efforts: Vec::new(),
                auth_methods: Vec::new(),
                active_binding: Some(AgentBinding::NativeOfficial),
                capabilities: AgentCapabilities {
                    streaming: true,
                    native_session_resume: true,
                    tool_permissions: true,
                    structured_diff: true,
                    vision: false,
                    cost_reporting: false,
                    ..Default::default()
                },
                permission_schema: Default::default(),
                install_hint: None,
                login_hint: None,
                diagnostics: None,
            },
            last_ctx: Arc::clone(&captured),
        }));
    }

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "RepoP1".to_owned(),
                root_path: ws_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;

    // 1. Save SharedAgentsMd rule -> written into AGENTS.md managed block, outside header byte-identical!
    let shared_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::SharedAgentsMd),
                content_md: "SHARED_BLOCK_RULE_101: Use pnpm everywhere".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(shared_rule.storage, MemoryStorage::SharedAgentsMd);
    let on_disk = std::fs::read_to_string(ws_dir.join("AGENTS.md"))?;
    assert!(on_disk.starts_with(agents_header));
    assert!(on_disk.contains(LEGATO_BLOCK_BEGIN_LINE));
    assert!(on_disk.contains("- SHARED_BLOCK_RULE_101: Use pnpm everywhere"));
    assert!(on_disk.contains(LEGATO_BLOCK_END_LINE));

    // 2. Verify BOTH AGENTS.md and CLAUDE.md are discovered, and SharedAgentsMd isn't duplicated for Codex
    let thr_claude: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Claude dual doc".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let run_c: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_claude.id.clone(),
                prompt: "Check docs".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &run_c.run.id).await;
    let claude_ctx = captured
        .lock()
        .map_err(|_| "poison")?
        .last()
        .and_then(|(_, c)| c.clone())
        .unwrap_or_default();
    assert!(claude_ctx.contains("SHARED_BLOCK_RULE_101"));
    assert!(claude_ctx.contains("Keep this header byte-for-byte intact!"));
    assert!(claude_ctx.contains("CLAUDE_DOC_SENTINEL_777"));

    let thr_codex: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Codex dedup".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let run_x: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thr_codex.id.clone(),
                prompt: "Check docs".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "codex".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let evs_x = wait_run_succeeded(&mut events, &run_x.run.id).await;
    let codex_receipt = evs_x
        .iter()
        .find_map(|e| match e {
            PushEvent::HandoffPrepared(h) if h.run_id == run_x.run.id => Some(h),
            _ => None,
        })
        .ok_or("missing codex receipt")?;
    // Receipt still reports the shared rule as active for UI visibility
    assert!(codex_receipt.memory_ids.contains(&shared_rule.id));
    let codex_ctx = captured
        .lock()
        .map_err(|_| "poison")?
        .last()
        .and_then(|(_, c)| c.clone())
        .unwrap_or_default();
    // Codex reads AGENTS.md natively -> no duplicate under "## Rules (Always Apply)"
    assert!(!codex_ctx.contains("## Rules (Always Apply)"));

    // 3. External edit to AGENTS.md managed block -> watcher pushes MemoryUpdated and memory.list reflects it!
    let edited_disk = on_disk.replace(
        "- SHARED_BLOCK_RULE_101: Use pnpm everywhere",
        "- SHARED_BLOCK_RULE_101: Use pnpm everywhere\n- EXTERNAL_GIT_PULL_RULE_202: Never touch legacy/",
    );
    std::fs::write(ws_dir.join("AGENTS.md"), &edited_disk)?;
    let mut saw_memory_push = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_, PushEvent::MemoryUpdated(ev)))) =
            tokio::time::timeout(Duration::from_millis(200), events.recv()).await
            && ev.workspace_id.as_deref() == Some(ws.id.as_str())
        {
            saw_memory_push = true;
            break;
        }
    }
    assert!(
        saw_memory_push,
        "external edit to AGENTS.md must emit PushEvent::MemoryUpdated"
    );
    let after_sync: MemoryListResult = client
        .call(
            "memory.list",
            &MemoryListParams {
                scope: Some(MemoryScope::Workspace),
                workspace_id: Some(ws.id.clone()),
                kind: Some(MemoryKind::Rule),
                state: Some(MemoryState::Active),
                query: None,
            },
        )
        .await?;
    assert!(
        after_sync
            .items
            .iter()
            .any(|i| i.content_md.contains("EXTERNAL_GIT_PULL_RULE_202"))
    );

    // 4. First-run import scan & apply (read-only on source files!)
    let scan: MemoryImportScanResult = client
        .call(
            "memory.import_scan",
            &MemoryImportScanParams {
                workspace_id: Some(ws.id.clone()),
            },
        )
        .await?;
    let cursor_cand = scan
        .candidates
        .iter()
        .find(|c| c.content_md.contains("CURSOR_IMPORT_SENTINEL_888"))
        .cloned()
        .ok_or("missing cursor import candidate")?;
    let applied: MemoryImportApplyResult = client
        .call(
            "memory.import_apply",
            &MemoryImportApplyParams {
                workspace_id: Some(ws.id.clone()),
                items: vec![MemoryImportApplyItem {
                    scope: cursor_cand.scope,
                    workspace_id: Some(ws.id.clone()),
                    kind: cursor_cand.kind,
                    storage: Some(MemoryStorage::Local),
                    content_md: cursor_cand.content_md.clone(),
                    source_path: cursor_cand.source_path.clone(),
                }],
            },
        )
        .await?;
    assert_eq!(applied.imported.len(), 1);

    // 5. 55+ memories -> preview_injection stays within budget and ranks prompt-relevant first!
    for idx in 0..55 {
        let _: MemoryItem = client
            .call(
                "memory.upsert",
                &MemoryUpsertParams {
                    id: None,
                    scope: MemoryScope::Workspace,
                    workspace_id: Some(ws.id.clone()),
                    kind: MemoryKind::Memory,
                    storage: Some(MemoryStorage::Local),
                    content_md: format!("Background memo #{idx} regarding unrelated CSS spacing"),
                    source: None,
                    ..Default::default()
                },
            )
            .await?;
    }
    let target: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: "Daemon database migrations live in crates/legato-db/src/store.rs"
                    .to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    let preview: MemoryPreviewInjectionResult = client
        .call(
            "memory.preview_injection",
            &MemoryPreviewInjectionParams {
                thread_id: None,
                workspace_id: Some(ws.id.clone()),
                agent_id: Some("claude".to_owned()),
                prompt: "Where do legato-db database migrations live?".to_owned(),
                excluded_memory_ids: Vec::new(),
            },
        )
        .await?;
    assert!(preview.memories.len() <= 8);
    assert!(preview.memories_tokens_est <= 1500);
    assert_eq!(
        preview.memories.first().map(|m| m.id.as_str()),
        Some(target.id.as_str())
    );

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn memory_p3_mcp_remember_recall_no_silent_activation_and_cli_export()
-> Result<(), Box<dyn std::error::Error>> {
    use legato_daemon::test_support::RunMcpRegistration;
    use legato_daemon::test_support::export_memory_to_cli;
    use legato_daemon::test_support::{
        AdapterRunOutput, AdapterRunRequest, AgentAdapter, BoxFuture,
    };
    use legato_protocol::{
        AgentInfo, McpBridgeRpcParams, McpBridgeRpcResult, MemoryExportToCliParams, MemoryItem,
        MemoryKind, MemoryResolveSuggestionParams, MemoryScope, MemoryState, MemoryStorage,
        MemoryUpsertParams, RpcError,
    };
    use std::sync::{Arc, Mutex};

    type CapturedCtxLog = Arc<Mutex<Vec<(String, Option<String>)>>>;

    #[derive(Debug)]
    struct CaptureCtxP3 {
        info: AgentInfo,
        last_ctx: CapturedCtxLog,
    }

    impl AgentAdapter for CaptureCtxP3 {
        fn id(&self) -> &str {
            &self.info.id
        }
        fn info(&self) -> AgentInfo {
            self.info.clone()
        }
        fn run_streaming(
            &self,
            req: AdapterRunRequest,
            chunk_tx: tokio::sync::mpsc::UnboundedSender<String>,
        ) -> BoxFuture<'_, Result<AdapterRunOutput, RpcError>> {
            let id = self.info.id.clone();
            let store = Arc::clone(&self.last_ctx);
            Box::pin(async move {
                if req.role_label == "LegatoHiddenSummary" {
                    return Ok(AdapterRunOutput {
                        full_text: r#"{"headline":"ok","summary":"ok","outcome":"succeeded","next_steps":[]}"#.to_owned(),
                        native_session_id: None,
                        tokens_in: 2,
                        tokens_out: 2,
                        stderr_diagnostics: None,
                        discovered_acp_modes: None,
                    });
                }
                if let Ok(mut g) = store.lock() {
                    g.push((id.clone(), req.system_context.clone()));
                }
                let _ = chunk_tx.send("done".to_owned());
                Ok(AdapterRunOutput {
                    full_text: "done".to_owned(),
                    native_session_id: Some(format!("s_p3_{id}")),
                    tokens_in: 5,
                    tokens_out: 5,
                    stderr_diagnostics: None,
                    discovered_acp_modes: None,
                })
            })
        }
    }

    let tmp = tempdir()?;
    let ws_a_dir = tmp.path().join("ws_a");
    let ws_b_dir = tmp.path().join("ws_b");
    let fake_home = tmp.path().join("fake_home");
    std::fs::create_dir_all(&ws_a_dir)?;
    std::fs::create_dir_all(&ws_b_dir)?;
    std::fs::create_dir_all(fake_home.join(".claude"))?;
    std::fs::create_dir_all(fake_home.join(".codex"))?;
    let orig_claude_md = "# User Claude Global Notes\nKeep verbatim!\n";
    std::fs::write(fake_home.join(".claude/CLAUDE.md"), orig_claude_md)?;

    let cfg = DaemonConfig {
        home_dir: tmp.path().join("legato_home"),
        socket_path: tmp.path().join("legatod.sock"),
        db_path: tmp.path().join("legato.sqlite3"),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: Duration::ZERO,
    };
    let handle = start_server(cfg).await?;
    let mut events = handle.state.events_tx.subscribe();

    let captured: CapturedCtxLog = Arc::new(Mutex::new(Vec::new()));
    let harnesses = ["claude", "codex", "agy", "kimi", "opencode", "pi", "dsh"];
    for h in harnesses {
        handle.state.agents.register_custom(Arc::new(CaptureCtxP3 {
            info: make_test_agent_info(h),
            last_ctx: Arc::clone(&captured),
        }));
    }

    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws_a: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Alpha".to_owned(),
                root_path: ws_a_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let ws_b: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "Beta".to_owned(),
                root_path: ws_b_dir.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let thr_a: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_a.id.clone(),
                project_id: None,
                title: "Alpha MCP".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let thr_b: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_b.id.clone(),
                project_id: None,
                title: "Beta MCP".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Seed an active workspace A rule (which will later be replaced on conflict) and a personal rule.
    let old_pkg_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "OLD_PKG_RULE: Use npm for builds".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;
    let personal_rule: MemoryItem = client
        .call(
            "memory.upsert",
            &MemoryUpsertParams {
                id: None,
                scope: MemoryScope::Personal,
                workspace_id: None,
                kind: MemoryKind::Rule,
                storage: Some(MemoryStorage::Local),
                content_md: "PERSONAL_STYLE_RULE: Reply concisely".to_owned(),
                source: None,
                ..Default::default()
            },
        )
        .await?;

    // Register run sessions for Workspace A and Workspace B inside McpHub.
    let inj_a = handle
        .state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws_a.id.clone(),
            workspace_name: ws_a.name.clone(),
            workspace_root: ws_a_dir.clone(),
            thread_id: thr_a.id.clone(),
            thread_title: thr_a.title.clone(),
            run_id: "run_mcp_a_1".to_owned(),
            node_id: "node_a_1".to_owned(),
            agent_id: "claude".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "Investigate package manager".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: handle.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(fake_home.clone()),
            carry_over_grants: None,
        })
        .await;
    let inj_b = handle
        .state
        .mcp_hub
        .prepare_run_injection(RunMcpRegistration {
            workspace_id: ws_b.id.clone(),
            workspace_name: ws_b.name.clone(),
            workspace_root: ws_b_dir.clone(),
            thread_id: thr_b.id.clone(),
            thread_title: thr_b.title.clone(),
            run_id: "run_mcp_b_1".to_owned(),
            node_id: "node_b_1".to_owned(),
            agent_id: "codex".to_owned(),
            slot_key: None,
            slot_label: None,
            original_input: "Inspect beta".to_owned(),
            gateway_target_id: None,
            gateway_model: None,
            socket_path: handle.socket_path.clone(),
            hub_binary_override: None,
            user_home_override: Some(fake_home.clone()),
            carry_over_grants: None,
        })
        .await;

    // 1. tools/list exposes legato_remember, legato_recall, legato_list_memory, legato_list_rules
    let list_res: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &McpBridgeRpcParams {
                run_token: Some(inj_a.run_token.clone()),
                request: serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/list",
                    "params": {}
                }),
            },
        )
        .await?;
    let tools_arr = list_res
        .response
        .as_ref()
        .and_then(|r| r.pointer("/result/tools"))
        .and_then(serde_json::Value::as_array)
        .ok_or("missing tools/list array")?;
    let tool_names: Vec<&str> = tools_arr
        .iter()
        .filter_map(|t| t.get("name").and_then(serde_json::Value::as_str))
        .collect();
    assert!(tool_names.contains(&"legato_remember"));
    assert!(tool_names.contains(&"legato_recall"));
    assert!(tool_names.contains(&"legato_list_memory"));
    assert!(tool_names.contains(&"legato_list_rules"));

    // 2. legato_remember creates ONLY Suggested (NEVER Active), emits MemorySuggested, deduplicates & caps at 3/run.
    let remember_call = |id: u64, content: &str, kind: &str| McpBridgeRpcParams {
        run_token: Some(inj_a.run_token.clone()),
        request: serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": "legato_remember",
                "arguments": {
                    "content": content,
                    "scope_hint": "workspace",
                    "kind_hint": kind
                }
            }
        }),
    };

    let parse_tool_json =
        |res: &McpBridgeRpcResult| -> Result<serde_json::Value, Box<dyn std::error::Error>> {
            let txt = res
                .response
                .as_ref()
                .and_then(|r| r.pointer("/result/content/0/text"))
                .and_then(serde_json::Value::as_str)
                .ok_or("missing MCP tool text content")?;
            Ok(serde_json::from_str(txt)?)
        };

    let r1: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &remember_call(
                2,
                "SUGGESTED_PNPM_SECRET_999: Use pnpm instead of npm",
                "rule",
            ),
        )
        .await?;
    let r1_json = parse_tool_json(&r1)?;
    assert_eq!(
        r1_json.get("status").and_then(serde_json::Value::as_str),
        Some("suggested")
    );
    assert_eq!(
        r1_json.get("active").and_then(serde_json::Value::as_bool),
        Some(false)
    );
    let suggested_id = r1_json
        .pointer("/item/id")
        .and_then(serde_json::Value::as_str)
        .ok_or("missing suggested item id")?
        .to_owned();
    assert_eq!(
        r1_json
            .pointer("/item/state")
            .and_then(serde_json::Value::as_str),
        Some("suggested")
    );

    // Verify PushEvent::MemorySuggested arrived on the event bus.
    let mut saw_suggested_push = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_, PushEvent::MemorySuggested(item)))) =
            tokio::time::timeout(Duration::from_millis(150), events.recv()).await
            && item.id == suggested_id
        {
            assert_eq!(item.state, MemoryState::Suggested);
            saw_suggested_push = true;
            break;
        }
    }
    assert!(
        saw_suggested_push,
        "legato_remember must emit PushEvent::MemorySuggested"
    );

    // Duplicate suggestion is skipped.
    let r_dup: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &remember_call(
                3,
                "SUGGESTED_PNPM_SECRET_999: Use pnpm instead of npm",
                "rule",
            ),
        )
        .await?;
    assert_eq!(
        parse_tool_json(&r_dup)?
            .get("status")
            .and_then(serde_json::Value::as_str),
        Some("skipped")
    );

    // 2nd and 3rd suggestions succeed; 4th hits per-run cap of 3.
    let r2: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &remember_call(4, "Second repo fact", "memory"),
        )
        .await?;
    assert_eq!(
        parse_tool_json(&r2)?
            .get("status")
            .and_then(serde_json::Value::as_str),
        Some("suggested")
    );
    let r3: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &remember_call(5, "Third repo fact", "memory"),
        )
        .await?;
    assert_eq!(
        parse_tool_json(&r3)?
            .get("status")
            .and_then(serde_json::Value::as_str),
        Some("suggested")
    );
    let r4: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &remember_call(6, "Fourth fact exceeds cap", "memory"),
        )
        .await?;
    assert_eq!(
        parse_tool_json(&r4)?
            .get("status")
            .and_then(serde_json::Value::as_str),
        Some("skipped")
    );

    // 3. Unconfirmed Suggested items NEVER appear in legato_recall, legato_list_memory, OR ANY of the 7 Harnesses!
    let recall_before: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &McpBridgeRpcParams {
                run_token: Some(inj_a.run_token.clone()),
                request: serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {
                        "name": "legato_recall",
                        "arguments": { "query": "SUGGESTED_PNPM_SECRET_999" }
                    }
                }),
            },
        )
        .await?;
    let recall_before_txt = recall_before
        .response
        .as_ref()
        .and_then(|r| r.pointer("/result/content/0/text"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    assert!(
        !recall_before_txt.contains("SUGGESTED_PNPM_SECRET_999"),
        "Suggested item must NEVER appear in legato_recall before acceptance"
    );

    let list_b: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &McpBridgeRpcParams {
                run_token: Some(inj_b.run_token.clone()),
                request: serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 8,
                    "method": "tools/call",
                    "params": {
                        "name": "legato_list_memory",
                        "arguments": {}
                    }
                }),
            },
        )
        .await?;
    let list_b_txt = list_b
        .response
        .as_ref()
        .and_then(|r| r.pointer("/result/content/0/text"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    assert!(list_b_txt.contains(&personal_rule.content_md));
    assert!(
        !list_b_txt.contains("OLD_PKG_RULE"),
        "Workspace B legato_list_memory must NEVER see Workspace A's items"
    );

    for h in harnesses {
        let t_check: Thread = client
            .call(
                "thread.create",
                &ThreadCreateParams {
                    title_is_placeholder: false,
                    workspace_id: ws_a.id.clone(),
                    project_id: None,
                    title: format!("No-silent {h}"),
                    mode: WorkspaceMode::Engineering,
                },
            )
            .await?;
        let run: RunStartResult = client
            .call(
                "run.start",
                &RunStartParams {
                    title_input: None,
                    thread_id: t_check.id,
                    prompt: "Which package manager should we use?".to_owned(),
                    shape: RunShape::Single,
                    agents: vec![AgentSelection {
                        agent_id: h.to_owned(),
                        model: Some("default".to_owned()),
                        reasoning_effort: None,
                        role_tag: None,
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    }],
                    isolation_mode: IsolationMode::DirectSnapshot,
                    permission_mode: None,
                    native_permission: None,
                    smart_risk_assist: None,
                    workflow_yaml: None,
                    workflow_def_id: None,
                    references: Vec::new(),
                    excluded_memory_ids: Vec::new(),
                    ..Default::default()
                },
            )
            .await?;
        let _ = wait_run_succeeded(&mut events, &run.run.id).await;
        let ctx = captured
            .lock()
            .map_err(|_| "poison")?
            .last()
            .and_then(|(_, c)| c.clone())
            .unwrap_or_default();
        assert!(
            !ctx.contains("SUGGESTED_PNPM_SECRET_999"),
            "Harness {h} must NEVER receive unconfirmed Suggested memory"
        );
        assert!(ctx.contains("OLD_PKG_RULE"));
    }

    // 4. User clicks Accept with conflict replacement -> old rule archived, new rule active immediately!
    let accepted: MemoryItem = client
        .call(
            "memory.resolve_suggestion",
            &MemoryResolveSuggestionParams {
                id: suggested_id.clone(),
                accept: true,
                scope: Some(MemoryScope::Workspace),
                workspace_id: Some(ws_a.id.clone()),
                kind: Some(MemoryKind::Rule),
                storage: Some(MemoryStorage::Local),
                content_md: None,
                replace_memory_id: Some(old_pkg_rule.id.clone()),
            },
        )
        .await?;
    assert_eq!(accepted.state, MemoryState::Active);

    let recall_after: McpBridgeRpcResult = client
        .call(
            "mcp.bridge_rpc",
            &McpBridgeRpcParams {
                run_token: Some(inj_a.run_token.clone()),
                request: serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "tools/call",
                    "params": {
                        "name": "legato_recall",
                        "arguments": { "query": "SUGGESTED_PNPM_SECRET_999" }
                    }
                }),
            },
        )
        .await?;
    let recall_after_txt = recall_after
        .response
        .as_ref()
        .and_then(|r| r.pointer("/result/content/0/text"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    assert!(recall_after_txt.contains("SUGGESTED_PNPM_SECRET_999"));
    assert!(!recall_after_txt.contains("OLD_PKG_RULE"));

    let t_after: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws_a.id.clone(),
                project_id: None,
                title: "After accept".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let run_after: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: t_after.id,
                prompt: "Build the repo".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: Some("default".to_owned()),
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: None,
                workflow_def_id: None,
                references: Vec::new(),
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &run_after.run.id).await;
    let ctx_after = captured
        .lock()
        .map_err(|_| "poison")?
        .last()
        .and_then(|(_, c)| c.clone())
        .unwrap_or_default();
    assert!(ctx_after.contains("SUGGESTED_PNPM_SECRET_999"));
    assert!(!ctx_after.contains("OLD_PKG_RULE"));

    // 5. Verify D4: default usage NEVER touched fake_home CLI files; explicit export writes managed block + backup!
    assert_eq!(
        std::fs::read_to_string(fake_home.join(".claude/CLAUDE.md"))?,
        orig_claude_md
    );
    assert!(!fake_home.join(".codex/AGENTS.md").exists());

    let exported = export_memory_to_cli(
        &handle.state.store,
        &MemoryExportToCliParams {
            agent_id: "claude".to_owned(),
            scope: MemoryScope::Personal,
            workspace_id: None,
        },
        Some(&fake_home),
    )?;
    assert_eq!(exported.exported_count, 1);
    let backup_path = exported.backup_path.ok_or("expected backup before write")?;
    assert_eq!(std::fs::read_to_string(backup_path)?, orig_claude_md);
    let updated_claude_md = std::fs::read_to_string(fake_home.join(".claude/CLAUDE.md"))?;
    assert!(updated_claude_md.starts_with(orig_claude_md));
    assert!(updated_claude_md.contains("PERSONAL_STYLE_RULE: Reply concisely"));

    handle
        .state
        .mcp_hub
        .release_run_session(&inj_a.run_token)
        .await;
    handle
        .state
        .mcp_hub
        .release_run_session(&inj_b.run_token)
        .await;
    handle.shutdown().await;
    Ok(())
}
