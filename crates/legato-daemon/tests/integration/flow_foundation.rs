use std::process::Command;

use legato_client::DaemonClient;
use legato_protocol::{
    AgentSelection, BindingScopeKind, DiscussionRoomStatus, FuseStrategy, HunkMixPick,
    IsolationMode, LivingPlanDraft, PatchApplyMode, QueuedThreadMessage, RollbackMode,
    RunDiscardCompareParams, RunDiscardCompareResult, RunFuseParams, RunFuseResult, RunShape,
    RunStartParams, RunStartResult, RunStatus, Thread, ThreadCreateParams, ThreadGetParams,
    ThreadLedgerGetParams, ThreadLedgerGetResult, ThreadQueueDeleteParams, ThreadQueueDeleteResult,
    ThreadQueueMessageParams, ThreadRollbackParams, ThreadRollbackResult, ThreadSnapshot,
    WorkflowDeleteParams, WorkflowDeleteResult, WorkflowListResult, WorkflowPlanParams,
    WorkflowRecord, WorkflowSaveParams, Workspace, WorkspaceCreateParams, WorkspaceMode,
    WorktreeLeaseStatus,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

async fn start_test_daemon()
-> Result<(legato_daemon::DaemonHandle, tempfile::TempDir), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let handle = legato_daemon::start_server(test_config(dir.path(), None)).await?;
    Ok((handle, dir))
}

fn init_git_repo(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    for args in [
        &["init"][..],
        &["config", "user.email", "test@legato.dev"][..],
        &["config", "user.name", "Legato Test"][..],
    ] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {:?} failed", args);
    }
    std::fs::write(
        dir.join("main.txt"),
        "line 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\nline 10\n",
    )?;
    for args in [
        &["add", "."][..],
        &["commit", "-m", "initial commit"][..],
    ] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {:?} failed", args);
    }
    Ok(())
}

/// G6 + Compare Context Purity + Layer 1 ThreadLedger + Discard Negative Lesson:
/// Single(Claude) -> Compare(Claude, Codex) & Discard -> Single(Claude) preserves original `main`
/// native binding, does not pollute `messages` with discarded candidate bodies, and records lesson.
#[tokio::test]
async fn g6_scoped_bindings_compare_purity_and_discard_lesson()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let (handle, _dir) = start_test_daemon().await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "FlowRepo".to_owned(),
                root_path: repo.display().to_string(),
                mode: WorkspaceMode::Engineering,
                default_isolation: IsolationMode::WorktreeCow,
            },
        )
        .await?;
    let thread: Thread = client
        .call(
            "thread.create",
            &ThreadCreateParams {
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "G6 Isolation".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // 1. Single run with Claude establishes `main` native binding + ThreadLedger rev 1.
    let single1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Design modular router".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &single1.run.id).await;

    let main_sid_before = handle
        .state
        .store
        .get_scoped_native_binding(&thread.id, BindingScopeKind::Main, "", "claude")?
        .map(|(sid, _, _)| sid)
        .ok_or("expected main binding for claude after Single")?;

    let ledger1: ThreadLedgerGetResult = client
        .call(
            "thread.ledger_get",
            &ThreadLedgerGetParams {
                thread_id: thread.id.clone(),
                rev: None,
            },
        )
        .await?;
    let l1 = ledger1.ledger.ok_or("expected ledger rev 1 after Single")?;
    assert_eq!(l1.rev, 1);

    // 2. Compare run with Claude + Codex creates isolated worktrees & scoped bindings.
    let cmp: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Implement two router variants".to_owned(),
                shape: RunShape::Compare,
                agents: vec![
                    AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("A".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                    AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("B".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::WorktreeCow,
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &cmp.run.id).await;

    // Assert `main` native binding was NOT clobbered by Compare's Claude candidate!
    let main_sid_after_compare = handle
        .state
        .store
        .get_scoped_native_binding(&thread.id, BindingScopeKind::Main, "", "claude")?
        .map(|(sid, _, _)| sid)
        .ok_or("main binding disappeared after compare")?;
    assert_eq!(
        main_sid_before, main_sid_after_compare,
        "Compare branch must never clobber main native_binding (G6)"
    );

    // Assert Compare did NOT dump raw candidate bodies into untagged `messages`.
    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    let cmp_msgs: Vec<_> = snap
        .messages
        .iter()
        .filter(|m| m.run_id.as_deref() == Some(cmp.run.id.as_str()))
        .collect();
    assert_eq!(cmp_msgs.len(), 1);
    assert_eq!(cmp_msgs[0].tag.as_deref(), Some("compare_pending"));
    assert_eq!(snap.worktree_leases.len(), 2);
    assert!(snap
        .worktree_leases
        .iter()
        .all(|l| l.status == WorktreeLeaseStatus::AwaitingDecision));

    // 3. Discard Compare -> cleans worktrees & records 1-line negative lesson in ThreadLedger.
    let discarded: RunDiscardCompareResult = client
        .call(
            "run.discard_compare",
            &RunDiscardCompareParams {
                source_run_id: cmp.run.id.clone(),
                reason: Some("Too complex for initial milestone".to_owned()),
            },
        )
        .await?;
    assert_eq!(discarded.cleaned_leases, 2);
    assert!(discarded.recorded_lesson.is_some());

    let ledger2: ThreadLedgerGetResult = client
        .call(
            "thread.ledger_get",
            &ThreadLedgerGetParams {
                thread_id: thread.id.clone(),
                rev: None,
            },
        )
        .await?;
    let l2 = ledger2.ledger.ok_or("expected ledger rev 2 after discard")?;
    assert_eq!(l2.rev, 2);
    assert!(l2.constraints.iter().any(|c| c.negative_lesson));

    // Verify worktree paths were actually removed from disk.
    for lease in &snap.worktree_leases {
        assert!(
            !std::path::Path::new(&lease.worktree_path).exists(),
            "discarded worktree {} should be removed",
            lease.worktree_path
        );
    }

    handle.shutdown().await;
    Ok(())
}

/// G7 3-Tier Elastic Patch Apply (`Clean` -> `ThreeWay` -> Conflict preserves clean workspace)
/// + Surgical `MixByHunk` with staging worktree verification!
#[tokio::test]
async fn g7_elastic_three_way_patch_apply_and_staging_hunk_mix()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let (handle, _dir) = start_test_daemon().await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "ElasticRepo".to_owned(),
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
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "G7 Elastic".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    let run = handle.state.store.create_run(
        &thread.id,
        RunShape::Compare,
        IsolationMode::WorktreeCow,
        "Edit main.txt",
        Some("claude"),
        None,
    )?;

    // Patch A modifies line 10 (at bottom of file) against original HEAD.
    let diff_bottom = "diff --git a/main.txt b/main.txt\nindex 1111111..2222222 100644\n--- a/main.txt\n+++ b/main.txt\n@@ -8,3 +8,3 @@\n line 8\n line 9\n-line 10\n+line 10 updated by agent\n";
    let patch_a = handle.state.store.create_patch(
        &run.id,
        None,
        &thread.id,
        "Bottom edit",
        "updates line 10",
        None,
        None,
        None,
        diff_bottom,
        &[legato_protocol::PatchFileSummary {
            path: "main.txt".to_owned(),
            additions: 1,
            deletions: 1,
            status: "modified".to_owned(),
        }],
    )?;

    // Simulate external human edit at TOP of main.txt (non-overlapping line 1 -> shifts offsets).
    std::fs::write(
        repo.join("main.txt"),
        "human header A\nhuman header B\nline 1\nline 2\nline 3\nline 4\nline 5\nline 6\nline 7\nline 8\nline 9\nline 10\n",
    )?;

    // Adopt patch_a: Tier 1 `git apply` or Tier 2 `--3way` should merge cleanly without losing human lines!
    let adopted: RunFuseResult = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: run.id.clone(),
                strategy: FuseStrategy::AdoptCandidate,
                adopt_patch_id: Some(patch_a.id.clone()),
                apply_immediately: true,
                ..Default::default()
            },
        )
        .await?;
    assert!(matches!(
        adopted.apply_mode,
        Some(PatchApplyMode::Clean | PatchApplyMode::ThreeWay)
    ));
    let merged_content = std::fs::read_to_string(repo.join("main.txt"))?;
    assert!(merged_content.contains("human header A"));
    assert!(merged_content.contains("line 10 updated by agent"));

    // Now test genuine overlapping semantic conflict -> main workspace MUST remain 100% untouched (zero conflict markers)!
    let conflicting_diff = "diff --git a/main.txt b/main.txt\n--- a/main.txt\n+++ b/main.txt\n@@ -1,3 +1,3 @@\n-line 1\n+CONFLICTING_VERSION\n line 2\n line 3\n";
    let patch_conflict = handle.state.store.create_patch(
        &run.id,
        None,
        &thread.id,
        "Conflicting top edit",
        "conflicts with human header",
        None,
        None,
        None,
        conflicting_diff,
        &[legato_protocol::PatchFileSummary {
            path: "main.txt".to_owned(),
            additions: 1,
            deletions: 1,
            status: "modified".to_owned(),
        }],
    )?;
    let before_conflict = std::fs::read_to_string(repo.join("main.txt"))?;
    let conflict_res: Result<RunFuseResult, _> = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: run.id.clone(),
                strategy: FuseStrategy::AdoptCandidate,
                adopt_patch_id: Some(patch_conflict.id),
                apply_immediately: true,
                ..Default::default()
            },
        )
        .await;
    assert!(conflict_res.is_err(), "overlapping edit should fail cleanly");
    let after_conflict = std::fs::read_to_string(repo.join("main.txt"))?;
    assert_eq!(
        before_conflict, after_conflict,
        "main workspace must remain 100% untouched on semantic conflict"
    );
    assert!(!after_conflict.contains("<<<<<<<"));

    // Test MixByHunk with failing staging verification -> rejected BEFORE touching main workspace!
    let clean_diff = "diff --git a/main.txt b/main.txt\n--- a/main.txt\n+++ b/main.txt\n@@ -5,3 +5,3 @@\n line 3\n-line 4\n+line 4 mixed\n line 5\n";
    let patch_mix = handle.state.store.create_patch(
        &run.id,
        None,
        &thread.id,
        "Hunk candidate",
        "edits line 4",
        None,
        None,
        None,
        clean_diff,
        &[legato_protocol::PatchFileSummary {
            path: "main.txt".to_owned(),
            additions: 1,
            deletions: 1,
            status: "modified".to_owned(),
        }],
    )?;
    let bad_verify_res: Result<RunFuseResult, _> = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: run.id.clone(),
                strategy: FuseStrategy::MixByHunk,
                hunk_picks: vec![HunkMixPick {
                    patch_id: patch_mix.id.clone(),
                    file_path: "main.txt".to_owned(),
                    hunk_ids: vec!["main.txt#0".to_owned()],
                }],
                verify_before_apply: Some(true),
                instructions: Some("verify:exit 1".to_owned()),
                apply_immediately: true,
                ..Default::default()
            },
        )
        .await;
    assert!(bad_verify_res.is_err());
    assert!(
        !std::fs::read_to_string(repo.join("main.txt"))?.contains("line 4 mixed"),
        "failed staging verification must NOT modify main workspace"
    );

    // Passing staging verification applies the selected hunk cleanly!
    let good_verify: RunFuseResult = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: run.id,
                strategy: FuseStrategy::MixByHunk,
                hunk_picks: vec![HunkMixPick {
                    patch_id: patch_mix.id,
                    file_path: "main.txt".to_owned(),
                    hunk_ids: vec!["main.txt#0".to_owned()],
                }],
                verify_before_apply: Some(true),
                instructions: Some("verify:grep -q 'line 4 mixed' main.txt".to_owned()),
                apply_immediately: true,
                ..Default::default()
            },
        )
        .await?;
    assert!(good_verify.patch.is_some());
    assert!(std::fs::read_to_string(repo.join("main.txt"))?.contains("line 4 mixed"));

    handle.shutdown().await;
    Ok(())
}

/// D13 / G9 Three-State Rollback + Silent Queue + SQLite Workflow Persistence + Living Plan!
#[tokio::test]
async fn d13_three_state_rollback_queue_and_sqlite_workflows()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;
    let (handle, _dir) = start_test_daemon().await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "RollbackRepo".to_owned(),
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
                workspace_id: ws.id.clone(),
                project_id: None,
                title: "Rollback Thread".to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;

    // Run 1 captures pre-run snapshot of original main.txt.
    let run1: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "First turn".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "claude".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::DirectSnapshot,
                ..Default::default()
            },
        )
        .await?;
    let _ = wait_run_succeeded(&mut events, &run1.run.id).await;

    // Simulate edits made during/after run 1.
    std::fs::write(repo.join("main.txt"), "broken experimental edit\n")?;

    // Mode 1: ForkThread creates an independent copy up to run1.
    let forked: ThreadRollbackResult = client
        .call(
            "thread.rollback",
            &ThreadRollbackParams {
                thread_id: thread.id.clone(),
                target_run_id: run1.run.id.clone(),
                mode: RollbackMode::ForkThread,
            },
        )
        .await?;
    let forked_id = forked.forked_thread_id.ok_or("expected forked_thread_id")?;
    let forked_snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: forked_id,
            },
        )
        .await?;
    assert!(forked_snap.messages.len() >= 2);
    assert!(forked_snap.ledger.is_some());

    // Mode 2: CodeOnlyKeepMemory restores disk files & appends negative lesson without deleting chat.
    let code_only: ThreadRollbackResult = client
        .call(
            "thread.rollback",
            &ThreadRollbackParams {
                thread_id: thread.id.clone(),
                target_run_id: run1.run.id.clone(),
                mode: RollbackMode::CodeOnlyKeepMemory,
            },
        )
        .await?;
    assert!(code_only.restored_files >= 1);
    assert!(std::fs::read_to_string(repo.join("main.txt"))?.contains("line 10"));
    let ledger_after_code_only: ThreadLedgerGetResult = client
        .call(
            "thread.ledger_get",
            &ThreadLedgerGetParams {
                thread_id: thread.id.clone(),
                rev: None,
            },
        )
        .await?;
    assert!(
        ledger_after_code_only
            .ledger
            .ok_or("missing ledger")?
            .constraints
            .iter()
            .any(|c| c.negative_lesson)
    );

    // Mode 3: CodeAndChat restores disk, truncates messages & ledger, and invalidates main native_binding!
    std::fs::write(repo.join("main.txt"), "dirty again\n")?;
    let full_rb: ThreadRollbackResult = client
        .call(
            "thread.rollback",
            &ThreadRollbackParams {
                thread_id: thread.id.clone(),
                target_run_id: run1.run.id.clone(),
                mode: RollbackMode::CodeAndChat,
            },
        )
        .await?;
    assert!(full_rb.invalidated_bindings >= 1);
    assert!(
        handle
            .state
            .store
            .get_scoped_native_binding(&thread.id, BindingScopeKind::Main, "", "claude")?
            .is_none(),
        "CodeAndChat rollback must invalidate main native_binding (G9)"
    );
    assert!(std::fs::read_to_string(repo.join("main.txt"))?.contains("line 10"));

    // Silent Queue CRUD works end-to-end.
    let qm: QueuedThreadMessage = client
        .call(
            "thread.queue_message",
            &ThreadQueueMessageParams {
                board_enabled: None,
                drawing: None,
                user_input: None,
                thread_id: thread.id.clone(),
                prompt: "Queued follow-up".to_owned(),
                agents: vec![],
                references: vec![],
            },
        )
        .await?;
    let deleted: ThreadQueueDeleteResult = client
        .call(
            "thread.queue_delete",
            &ThreadQueueDeleteParams { id: qm.id },
        )
        .await?;
    assert!(deleted.deleted);

    // Living Plan + SQLite Workflow persistence & delete (no more in-memory savedCustomFlows).
    let plan: LivingPlanDraft = client
        .call(
            "workflow.plan_from_prompt",
            &WorkflowPlanParams {
                thread_id: thread.id.clone(),
                prompt: "Refactor auth and add tests".to_owned(),
                existing_yaml: None,
                existing_plan_id: None,
            },
        )
        .await?;
    assert!(plan.steps.len() >= 3);
    let saved: WorkflowRecord = client
        .call(
            "workflow.save",
            &WorkflowSaveParams {
                id: None,
                workspace_id: Some(ws.id.clone()),
                yaml_source: plan.yaml_source,
                schedule_cron: None,
                schedule_enabled: false,
            },
        )
        .await?;
    let listed: WorkflowListResult = client.call("workflow.list", &serde_json::json!({})).await?;
    assert!(listed.workflows.iter().any(|w| w.id == saved.id));
    let del_wf: WorkflowDeleteResult = client
        .call(
            "workflow.delete",
            &WorkflowDeleteParams {
                workflow_id: saved.id,
            },
        )
        .await?;
    assert!(del_wf.deleted);

    handle.shutdown().await;
    Ok(())
}

/// G12 Startup Reconciliation: interrupted runs, running discussion rooms, stale leases, and
/// orphan worktree directories are reconciled cleanly upon daemon restart.
#[tokio::test]
async fn g12_startup_reconciliation_cleans_interrupted_state_and_orphan_worktrees()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let home = dir.path().to_path_buf();
    let db_path = home.join("legato.sqlite3");
    let sock = home.join("legatod.sock");
    let orphan_wt = home.join("worktrees").join("orphan_dir_123");
    std::fs::create_dir_all(&orphan_wt)?;
    std::fs::write(orphan_wt.join("stale.txt"), "orphan")?;

    // Seed interrupted state directly in SQLite before booting daemon.
    {
        let store = legato_db::Store::open(&db_path)?;
        let ws = store.create_workspace(
            "RestartWS",
            &home.display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::WorktreeCow,
        )?;
        let thr = store.create_thread(&ws.id, None, "Crash Recovery", WorkspaceMode::Engineering)?;
        let run = store.create_run(
            &thr.id,
            RunShape::Discuss,
            IsolationMode::ReadOnly,
            "Interrupted discussion",
            Some("claude"),
            None,
        )?;
        store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
        store.set_thread_active_run(&thr.id, Some(&run.id))?;
        let _room = store.create_discussion_room(
            &thr.id,
            &run.id,
            "claude",
            &["claude".to_owned(), "codex".to_owned()],
            "Debate before crash",
            None,
            None,
        )?;
        let _lease = store.create_worktree_lease(
            &thr.id,
            &run.id,
            None,
            &home.display().to_string(),
            "/tmp/nonexistent-crashed-wt",
            None,
            None,
        )?;
    }

    // Boot daemon -> G12 reconciliation runs automatically before serving RPCs!
    let handle = legato_daemon::start_server(legato_daemon::DaemonConfig {
        home_dir: home.clone(),
        socket_path: sock,
        db_path: db_path.clone(),
        ws_port: None,
        allow_mock_fallback: true,
        live_cli_execution: false,
        mock_chunk_delay: std::time::Duration::from_millis(0),
    })
    .await?;

    let threads = handle.state.store.list_threads(None, true)?;
    let thr = threads.first().ok_or("missing seeded thread")?;
    assert!(
        thr.active_run_id.is_none(),
        "stale active_run_id must be cleared on restart"
    );
    let runs = handle.state.store.list_runs(&thr.id)?;
    assert_eq!(runs[0].status, RunStatus::Interrupted);
    let checkpoint = handle
        .state
        .store
        .resume_checkpoint(&runs[0].id)?
        .ok_or("missing checkpoint")?;
    assert_eq!(checkpoint.run_epoch, runs[0].run_epoch);
    // Discuss retains its room but does not offer a chat or workflow resume.
    assert!(
        handle
            .state
            .store
            .interruption_notice_id(&runs[0].id, runs[0].run_epoch)?
            .is_none()
    );

    let rooms = handle.state.store.list_discussion_rooms(&thr.id)?;
    assert_eq!(rooms[0].status, DiscussionRoomStatus::AwaitingDecision);

    let leases = handle
        .state
        .store
        .list_worktree_leases_for_thread(&thr.id)?;
    assert_eq!(leases[0].status, WorktreeLeaseStatus::Cleaned);

    assert!(
        !orphan_wt.exists(),
        "orphan worktree directory must be garbage-collected on startup"
    );

    handle.shutdown().await;
    Ok(())
}
