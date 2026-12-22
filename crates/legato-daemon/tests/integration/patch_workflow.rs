use std::time::Duration;

use legato_client::DaemonClient;
use legato_daemon::start_server;
use legato_protocol::{
    AgentSelection, AttentionDecisionAction, AttentionKind, AttentionResolveParams,
    AttentionResolveResult, ErrorCode, FilePatchPick, FuseStrategy, GitCommitParams,
    GitCommitResult, GitGenerateCommitParams, GitGenerateCommitResult, GitStageParams,
    GitStatusParams, GitStatusSummary, IsolationMode, PatchApplyHunksParams, PatchApplyStatus,
    PatchGetDiffParams, PatchGetDiffResult, PushEvent, RuleCategory, RuleMemory,
    RulePromoteFromRunParams, RuleScope, RunCrossDiscussParams, RunFuseParams, RunFuseResult,
    RunInviteAgentParams, RunShape, RunStartParams, RunStartResult, RunStatus, TerminalBlock,
    TerminalRunParams, TerminalTroubleshootParams, Thread, ThreadCreateParams, WorkflowDef,
    WorkflowNode, WorkflowRenderYamlParams, WorkflowRenderYamlResult, WorkflowSaveRepoParams,
    WorkflowSaveRepoResult, WorkflowTemplatesParams, WorkflowTemplatesResult, Workspace,
    WorkspaceCreateParams, WorkspaceMode, WorkspaceReadFileParams, WorkspaceReadFileResult,
    WorkspaceWriteFileParams, WorkspaceWriteFileResult,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

#[tokio::test]
async fn m2_compare_cross_discuss_mix_by_file_hunk_apply_and_safe_edit()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".github/workflows"))?;
    std::fs::write(
        repo.join("arch.rs"),
        "fn part_a() {\n    let x = 1;\n}\n\n\n\n\n\n\nfn part_b() {\n    let y = 1;\n}\n",
    )?;
    std::fs::write(repo.join("tests.rs"), "fn test_old() { assert!(true); }\n")?;
    std::fs::write(repo.join(".github/workflows/ci.yml"), "name: CI\n")?;
    std::fs::write(repo.join(".env"), "SECRET=keep_out\n")?;

    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec!["add", "arch.rs", "tests.rs", ".github/workflows/ci.yml"],
        vec!["commit", "-q", "-m", "initial"],
    ] {
        let st = std::process::Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()?;
        assert!(st.success());
    }

    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "FlagshipRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;

    // 1. Safe workspace inline read/write allows `.github/**` and blocks `.env`
    let written: WorkspaceWriteFileResult = client
        .call(
            "workspace.write_file",
            &WorkspaceWriteFileParams {
                workspace_id: ws.id.clone(),
                rel_path: ".github/workflows/ci.yml".to_owned(),
                content: "name: CI v2\n".to_owned(),
                worktree_path: None,
                expected_mtime_ms: None,
            },
        )
        .await?;
    assert_eq!(written.bytes_written, 12);
    let read_back: WorkspaceReadFileResult = client
        .call(
            "workspace.read_file",
            &WorkspaceReadFileParams {
                workspace_id: ws.id.clone(),
                rel_path: ".github/workflows/ci.yml".to_owned(),
                worktree_path: None,
            },
        )
        .await?;
    assert_eq!(read_back.content, "name: CI v2\n");
    let blocked = client
        .call::<_, WorkspaceReadFileResult>(
            "workspace.read_file",
            &WorkspaceReadFileParams {
                workspace_id: ws.id.clone(),
                rel_path: ".env".to_owned(),
                worktree_path: None,
            },
        )
        .await;
    assert!(matches!(blocked, Err(err) if err.code == ErrorCode::Unauthorized));

    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id,
                project_id: None,
                title: "Compare -> Cross-Discuss -> MixByFile -> Hunk Apply".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // 2. Compare run creates isolated per-candidate worktrees
    let compare: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Refactor architecture and tests".to_owned(),
                shape: RunShape::Compare,
                agents: vec![
                    AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Architect".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                    AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Tester".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::WorktreeCow,
                workflow_yaml: None,
                workflow_def_id: None,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &compare.run.id).await;
    let nodes = handle.state.store.list_run_nodes_for_run(&compare.run.id)?;
    assert_eq!(nodes.len(), 2);
    assert!(nodes[0].worktree_path.is_some());
    assert!(nodes[1].worktree_path.is_some());
    assert_ne!(nodes[0].worktree_path, nodes[1].worktree_path);

    // 3. One-click Cross-Discuss from Compare + Invite 3rd agent + Promote Decision
    let discussed: RunStartResult = client
        .call(
            "run.cross_discuss",
            &RunCrossDiscussParams {
                source_run_id: compare.run.id.clone(),
                focus_prompt: Some("Critique modularity and edge cases".to_owned()),
                agents: vec![],
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &discussed.run.id).await;
    assert_eq!(discussed.run.shape, RunShape::Discuss);

    let invited: RunStartResult = client
        .call(
            "run.invite_agent",
            &RunInviteAgentParams {
                source_run_id: compare.run.id.clone(),
                agent: AgentSelection {
                    agent_id: "agy".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Challenger".to_owned()),
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                },
                prompt: None,
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &invited.run.id).await;

    let promoted: RuleMemory = client
        .call(
            "rule.promote_from_run",
            &RulePromoteFromRunParams {
                run_id: discussed.run.id.clone(),
                title: "Adopt modular architecture + strict tests".to_owned(),
                scope: RuleScope::Thread,
                scope_id: Some(thread.id.clone()),
                excerpt: None,
            },
        )
        .await?;
    assert_eq!(promoted.category, RuleCategory::Decision);
    assert_eq!(
        promoted.source_run_id.as_deref(),
        Some(discussed.run.id.as_str())
    );

    // 4. MixByFile Fuse: pick `arch.rs` from Candidate A + `tests.rs` from Candidate B
    let diff_a = "\
diff --git a/arch.rs b/arch.rs
--- a/arch.rs
+++ b/arch.rs
@@ -1,3 +1,3 @@
 fn part_a() {
-    let x = 1;
+    let x = 10;
 }
@@ -10,3 +10,3 @@
 fn part_b() {
-    let y = 1;
+    let y = 20;
 }
";
    let diff_b = "\
diff --git a/tests.rs b/tests.rs
--- a/tests.rs
+++ b/tests.rs
@@ -1,1 +1,1 @@
-fn test_old() { assert!(true); }
+fn test_new() { assert_eq!(10 + 20, 30); }
";
    let patch_a = handle.state.store.create_patch(
        &compare.run.id,
        Some(&nodes[0].id),
        &thread.id,
        "Candidate A (Claude)",
        "arch.rs modified",
        None,
        None,
        None,
        diff_a,
        &[],
    )?;
    let patch_b = handle.state.store.create_patch(
        &compare.run.id,
        Some(&nodes[1].id),
        &thread.id,
        "Candidate B (Codex)",
        "tests.rs modified",
        None,
        None,
        None,
        diff_b,
        &[],
    )?;

    let fused: RunFuseResult = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: compare.run.id.clone(),
                strategy: FuseStrategy::MixByFile,
                adopt_patch_id: None,
                file_picks: vec![
                    FilePatchPick {
                        file_path: "arch.rs".to_owned(),
                        patch_id: patch_a.id.clone(),
                    },
                    FilePatchPick {
                        file_path: "tests.rs".to_owned(),
                        patch_id: patch_b.id.clone(),
                    },
                ],
                synthesizer: None,
                instructions: None,
                apply_immediately: false,
                ..Default::default()
            },
        )
        .await?;
    let fused_patch = fused.patch.ok_or("missing fused patch")?;
    assert_eq!(fused_patch.files_changed.len(), 2);

    // 5. Hunk-level selective apply: inspect hunks and apply ONLY arch.rs#1 (y = 20) + tests.rs#0
    let diff_res: PatchGetDiffResult = client
        .call(
            "patch.get_diff",
            &PatchGetDiffParams {
                patch_id: fused_patch.id.clone(),
            },
        )
        .await?;
    assert_eq!(diff_res.files.len(), 2);
    assert_eq!(diff_res.files[0].hunks.len(), 2);

    let hunk_applied: legato_protocol::Patch = client
        .call(
            "patch.apply_hunks",
            &PatchApplyHunksParams {
                patch_id: fused_patch.id,
                hunk_ids: vec!["arch.rs#1".to_owned(), "tests.rs#0".to_owned()],
            },
        )
        .await?;
    assert_eq!(hunk_applied.apply_status, PatchApplyStatus::Applied);

    let arch_final = std::fs::read_to_string(repo.join("arch.rs"))?;
    assert!(
        arch_final.contains("let x = 1;"),
        "unselected hunk #0 must remain untouched"
    );
    assert!(
        arch_final.contains("let y = 20;"),
        "selected hunk #1 must be applied"
    );
    let tests_final = std::fs::read_to_string(repo.join("tests.rs"))?;
    assert!(tests_final.contains("test_new"));

    // 6. Linear Shift+Cmd+Enter batch approval (`allow_similar` via AttentionBus two-phase waiters)
    // Strictly matches (harness, tool_name, normalized command verb, cwd) and refuses to auto-approve
    // unrelated commands like `rm -rf` even in the same run/group!
    let (a1, rx1) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: thread.workspace_id.clone(),
                workspace_name: "FlagshipRepo".to_owned(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: Some(compare.run.id.clone()),
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: Some(compare.run.id.clone()),
                title: "Run cargo test -p legato-db".to_owned(),
                question: "Allow running cargo test -p legato-db".to_owned(),
                consequence: "Executes test suite".to_owned(),
                evidence_json: serde_json::json!({
                    "harness": "claude",
                    "tool_name": "Bash",
                    "command": "cargo test -p legato-db",
                    "cwd": repo.display().to_string()
                })
                .to_string(),
                options: Vec::new(),
                original_input: "Test batch".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;
    let (a2, rx2) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: thread.workspace_id.clone(),
                workspace_name: "FlagshipRepo".to_owned(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: Some(compare.run.id.clone()),
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: Some(compare.run.id.clone()),
                title: "Run cargo test -p legato-daemon".to_owned(),
                question: "Allow running cargo test -p legato-daemon".to_owned(),
                consequence: "Executes daemon tests".to_owned(),
                evidence_json: serde_json::json!({
                    "harness": "claude",
                    "tool_name": "Bash",
                    "command": "cargo test -p legato-daemon",
                    "cwd": repo.display().to_string()
                })
                .to_string(),
                options: Vec::new(),
                original_input: "Test batch".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;
    let (a3_unrelated, _rx3) = handle
        .state
        .attention
        .raise_blocking_with_waiter(
            legato_db::NewAttentionItem {
                kind: AttentionKind::Permission,
                workspace_id: thread.workspace_id.clone(),
                workspace_name: "FlagshipRepo".to_owned(),
                thread_id: thread.id.clone(),
                thread_title: thread.title.clone(),
                run_id: Some(compare.run.id.clone()),
                node_id: None,
                agent_id: Some("claude".to_owned()),
                slot_key: None,
                slot_label: None,
                group_key: Some(compare.run.id.clone()),
                title: "Delete temp files".to_owned(),
                question: "Allow running rm -rf /tmp/foo".to_owned(),
                consequence: "Deletes files".to_owned(),
                evidence_json: serde_json::json!({
                    "harness": "claude",
                    "tool_name": "Bash",
                    "command": "rm -rf /tmp/foo",
                    "cwd": repo.display().to_string()
                })
                .to_string(),
                options: Vec::new(),
                original_input: "Test batch".to_owned(),
                summary: None,
                summary_state: legato_protocol::AttentionSummaryState::None,
                resolver_ref: None,
            },
            false,
        )
        .await?;
    tokio::spawn(async move {
        if let Ok(env) = rx1.await {
            let _ = env.ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
        }
    });
    tokio::spawn(async move {
        if let Ok(env) = rx2.await {
            let _ = env.ack_tx.send(Ok(legato_protocol::NoteDeliveryMode::None));
        }
    });

    let batch_res: AttentionResolveResult = client
        .call(
            "attention.resolve",
            &AttentionResolveParams {
                item_id: a1.id,
                expected_version: a1.version,
                client_request_id: "req_batch_similar_1".to_owned(),
                action: AttentionDecisionAction::AllowSimilar,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: None,
                chosen_node_id: None,
                decided_by: None,
                command_override: None,
                exit_plan_action: None,
            },
        )
        .await?;
    assert_eq!(batch_res.auto_resolved_ids, vec![a2.id]);
    // Unrelated destructive command `a3_unrelated` MUST remain pending!
    let remaining_perms: Vec<String> = handle
        .state
        .attention
        .list(&legato_protocol::AttentionListParams {
            lane: Some(legato_protocol::AttentionLane::Actionable),
            ..Default::default()
        })?
        .items
        .into_iter()
        .filter(|i| i.kind == AttentionKind::Permission)
        .map(|i| i.id)
        .collect();
    assert_eq!(remaining_perms, vec![a3_unrelated.id]);

    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn m3_repo_workflows_parallel_dag_osc133_terminal_redaction_and_minimal_git()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(&repo)?;
    std::fs::write(repo.join("README.md"), "# Legato Test Repo\n")?;

    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "test@legato.local"],
        vec!["config", "user.name", "Legato Test"],
        vec!["add", "README.md"],
        vec!["commit", "-q", "-m", "initial"],
    ] {
        let st = std::process::Command::new("git")
            .args(&args)
            .current_dir(&repo)
            .status()?;
        assert!(st.success());
    }

    let handle = start_server(test_config(tmp.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = client.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "M3Repo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::DirectSnapshot,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                title_is_placeholder: false,
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "M3 Verification".to_owned(),
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // 1. Bidirectional Canvas -> YAML render + Save to `.legato/workflows/parallel-ci.yaml`
    let rendered: WorkflowRenderYamlResult = client
        .call(
            "workflow.render_yaml",
            &WorkflowRenderYamlParams {
                workflow: WorkflowDef {
                    name: "Parallel CI".to_owned(),
                    description: "Run two sibling commands in parallel then summarize".to_owned(),
                    isolation: IsolationMode::ReadOnly,
                    clean_session_per_step: false,
                    defer_worktree_until_write: false,
                    frozen_fingerprint: Some("stale-plan".into()),
                    nodes: vec![
                        WorkflowNode {
                            id: "check_a".to_owned(),
                            kind: legato_protocol::NodeKind::Command,
                            label: Some("Check A".to_owned()),
                            deps: vec![],
                            agent: None,
                            model: None,
                            prompt: None,
                            command: Some("echo ok-a".to_owned()),
                            gate_prompt: None,
                            participants: vec![],
                            on_fail: None,
                            join_policy: legato_protocol::WorkflowJoinPolicy::AllSuccess,
                            routes: vec![],
                            max_reworks: None,
                            read_only: true,
                        },
                        WorkflowNode {
                            id: "check_b".to_owned(),
                            kind: legato_protocol::NodeKind::Command,
                            label: Some("Check B".to_owned()),
                            deps: vec![],
                            agent: None,
                            model: None,
                            prompt: None,
                            command: Some("echo ok-b".to_owned()),
                            gate_prompt: None,
                            participants: vec![],
                            on_fail: None,
                            join_policy: legato_protocol::WorkflowJoinPolicy::AllSuccess,
                            routes: vec![],
                            max_reworks: None,
                            read_only: true,
                        },
                        WorkflowNode {
                            id: "summary".to_owned(),
                            kind: legato_protocol::NodeKind::Agent,
                            label: Some("Triage".to_owned()),
                            deps: vec!["check_a".to_owned(), "check_b".to_owned()],
                            agent: Some("claude".to_owned()),
                            model: None,
                            prompt: Some("Summarize parallel checks".to_owned()),
                            command: None,
                            gate_prompt: None,
                            participants: vec![],
                            on_fail: None,
                            join_policy: legato_protocol::WorkflowJoinPolicy::AllSuccess,
                            routes: vec![],
                            max_reworks: None,
                            read_only: true,
                        },
                    ],
                },
            },
        )
        .await?;
    assert!(rendered.validation.valid);

    let saved_repo: WorkflowSaveRepoResult = client
        .call(
            "workflow.save_repo",
            &WorkflowSaveRepoParams {
                workspace_id: ws.id.clone(),
                slug: "parallel-ci".to_owned(),
                yaml_source: rendered.yaml_source.clone(),
            },
        )
        .await?;
    assert_eq!(saved_repo.rel_path, ".legato/workflows/parallel-ci.yaml");
    assert!(repo.join(&saved_repo.rel_path).is_file());

    let templates: WorkflowTemplatesResult = client
        .call(
            "workflow.templates",
            &WorkflowTemplatesParams {
                workspace_id: Some(ws.id.clone()),
            },
        )
        .await?;
    assert!(templates.templates.len() >= 4);
    assert!(
        templates
            .templates
            .iter()
            .any(|t| t.source == "repo" && t.name == "Parallel CI")
    );

    // Execute parallel layer DAG
    let dag_run: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                title_input: None,
                thread_id: thread.id.clone(),
                prompt: "Run Parallel CI".to_owned(),
                shape: RunShape::Dag,
                agents: vec![],
                isolation_mode: IsolationMode::ReadOnly,
                permission_mode: None,
                native_permission: None,
                smart_risk_assist: None,
                workflow_yaml: Some(rendered.yaml_source),
                workflow_def_id: None,
                references: vec![],
                excluded_memory_ids: Vec::new(),
                ..Default::default()
            },
        )
        .await?;
    let dag_events = wait_run_succeeded(&mut events, &dag_run.run.id).await;
    let frozen = handle.state.store.get_workflow_frozen_def(&dag_run.run.id)?
        .ok_or("missing frozen workflow")?;
    let executed = WorkflowDef::from_yaml(&frozen.yaml_source)?;
    assert_eq!(frozen.frozen_fingerprint, executed.compute_fingerprint());
    assert_eq!(executed.frozen_fingerprint, Some(frozen.frozen_fingerprint));
    assert!(dag_events.iter().any(|e| matches!(
        e,
        PushEvent::RunUpdated(r) if r.id == dag_run.run.id && r.status == RunStatus::Succeeded
    )));

    // 2. OSC-133 Terminal run with secret leak -> Troubleshoot auto-redacts API keys!
    let block: TerminalBlock = client
            .call(
                "terminal.run",
                &TerminalRunParams {
                    workspace_id: ws.id.clone(),
                    command: "echo 'OPENAI_API_KEY=sk-proj-supersecret1234567890' && echo 'compile failed at main.rs:9' && exit 2".to_owned(),
                },
            )
            .await?;

    let mut completed_block = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while completed_block.is_none() && tokio::time::Instant::now() < deadline {
        if let Ok(Ok((_seq, PushEvent::TerminalBlockUpdated(b)))) =
            tokio::time::timeout(Duration::from_secs(2), events.recv()).await
            && b.id == block.id
            && !b.running
        {
            completed_block = Some(b);
        }
    }
    let finished = completed_block.ok_or("terminal block did not complete")?;
    assert_eq!(finished.exit_code, Some(2));

    let trouble: RunStartResult = client
        .call(
            "terminal.troubleshoot",
            &TerminalTroubleshootParams {
                block_id: block.id,
                thread_id: thread.id.clone(),
                agent: AgentSelection {
                    agent_id: "codex".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                },
                extra_note: None,
            },
        )
        .await?;
    assert!(!trouble.run.prompt.contains("sk-proj-supersecret"));
    assert!(trouble.run.prompt.contains("[REDACTED]"));
    assert!(trouble.run.prompt.contains("compile failed at main.rs:9"));
    let _ = wait_run_succeeded(&mut events, &trouble.run.id).await;

    // 3. Minimal Git: status -> stage `.legato/workflows/parallel-ci.yaml` -> silent generate commit -> commit!
    let msg_count_before = handle.state.store.list_messages(&thread.id)?.len();
    let st1: GitStatusSummary = client
        .call(
            "git.status",
            &GitStatusParams {
                workspace_id: ws.id.clone(),
            },
        )
        .await?;
    assert!(st1.is_repo);
    assert!(
        st1.files
            .iter()
            .any(|f| f.path == ".legato/workflows/parallel-ci.yaml")
    );

    let st2: GitStatusSummary = client
        .call(
            "git.stage",
            &GitStageParams {
                workspace_id: ws.id.clone(),
                paths: vec![".legato/workflows/parallel-ci.yaml".to_owned()],
                stage: true,
            },
        )
        .await?;
    assert!(
        st2.files
            .iter()
            .any(|f| f.path == ".legato/workflows/parallel-ci.yaml" && f.staged)
    );

    let generated: GitGenerateCommitResult = client
        .call(
            "git.generate_commit",
            &GitGenerateCommitParams {
                workspace_id: ws.id.clone(),
            },
        )
        .await?;
    assert_eq!(generated.staged_files, 1);
    assert!(generated.message.contains("parallel-ci.yaml"));
    // Verify silent commit generation NEVER polluted the chat thread!
    assert_eq!(
        handle.state.store.list_messages(&thread.id)?.len(),
        msg_count_before
    );

    let committed: GitCommitResult = client
        .call(
            "git.commit",
            &GitCommitParams {
                workspace_id: ws.id.clone(),
                message: generated.message,
            },
        )
        .await?;
    assert!(!committed.commit_sha.is_empty());

    let st3: GitStatusSummary = client
        .call(
            "git.status",
            &GitStatusParams {
                workspace_id: ws.id,
            },
        )
        .await?;
    assert!(st3.files.is_empty());

    handle.shutdown().await;
    Ok(())
}
