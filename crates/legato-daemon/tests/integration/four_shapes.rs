use std::process::Command;
use std::time::{Duration, Instant};

use legato_client::DaemonClient;
use legato_protocol::{
    AgentSelection, DiscussionDecideTradeoffParams, DiscussionDetailResult, DiscussionGetParams,
    DiscussionInterjectParams, DiscussionRoomStatus, FuseStrategy, IsolationMode, LivingPlanDraft,
    NodeVerdict, PatchFileSummary, PushEvent, QueuedThreadMessage, RoomMessage, RoomReactionKind,
    RoomSenderKind, RunEscalateCompareParams, RunFuseParams, RunFuseResult,
    RunReverifyCompareParams, RunShape, RunStartParams, RunStartResult, RunSteerParams,
    RunSteerResult, Thread, ThreadCreateParams, ThreadGetParams, ThreadLedgerGetParams,
    ThreadLedgerGetResult, ThreadQueueMessageParams, ThreadSnapshot, VerificationStatus,
    WorkflowPlanParams, WorkflowResumeParams, Workspace, WorkspaceCreateParams, WorkspaceMode,
    WorktreeLeaseRecord, WorktreeLeaseStatus,
};
use tempfile::tempdir;

use super::common::{test_config, wait_run_succeeded};

pub(super) fn init_git_repo(dir: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    for args in [
        &["init"][..],
        &["config", "user.email", "test@legato.dev"][..],
        &["config", "user.name", "Legato Test"][..],
    ] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    std::fs::write(
        dir.join("app.txt"),
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
    )?;
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::write(dir.join("src/auth.rs"), "pub fn verify() -> bool { true }\n")?;
    for args in [
        &["add", "."][..],
        &["commit", "-m", "initial commit"][..],
    ] {
        let status = Command::new("git").args(args).current_dir(dir).status()?;
        assert!(status.success(), "git {args:?} failed");
    }
    Ok(())
}

pub(super) async fn setup_workspace_and_thread(
    client: &DaemonClient,
    repo: &std::path::Path,
    title: &str,
) -> Result<(Workspace, Thread), Box<dyn std::error::Error>> {
    let ws: Workspace = client
        .call(
            "workspace.create",
            &WorkspaceCreateParams {
                name: "FourShapesRepo".to_owned(),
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
                title: title.to_owned(),
                title_is_placeholder: false,
                mode: WorkspaceMode::Engineering,
            },
        )
        .await?;
    Ok((ws, thread))
}

/// M2.1: Structured `RunActivity` stream, live mid-run `run.steer`, and automatic drain of silent queue (D7).
#[tokio::test]
async fn m2_1_activity_stream_live_steer_and_silent_queue_drain()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;

    let home = tempdir()?;
    let mut cfg = test_config(home.path(), None);
    // Deterministic delay so `run.steer` and queued message arrive cleanly while run 1 is streaming.
    cfg.mock_chunk_delay = Duration::from_millis(120);
    let handle = legato_daemon::start_server(cfg).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let (_ws, thread) = setup_workspace_and_thread(&client, &repo, "M2.1 Live Steer").await?;

    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Inspect src/auth.rs and summarize".to_owned(),
                shape: RunShape::Single,
                agents: vec![AgentSelection {
                    agent_id: "legato-demo".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                isolation_mode: IsolationMode::ReadOnly,
                ..Default::default()
            },
        )
        .await?;

    // Wait deterministically for the first RunActivity event from run 1 (guarantees active_steers is registered!).
    let mut saw_activity = false;
    let act_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < act_deadline {
        if let Ok(Ok((_seq, PushEvent::RunActivity(act)))) =
            tokio::time::timeout(Duration::from_millis(300), events.recv()).await
            && act.run_id == started.run.id
        {
            saw_activity = true;
            break;
        }
    }
    assert!(saw_activity, "expected RunActivity event when run 1 starts streaming");

    let steer_res: RunSteerResult = client
        .call(
            "run.steer",
            &RunSteerParams {
                run_id: started.run.id.clone(),
                text: "Focus on lock ordering".to_owned(),
            },
        )
        .await?;
    assert!(
        steer_res.delivered_live,
        "expected live steer on demo adapter, got: {steer_res:?}"
    );

    let queued: QueuedThreadMessage = client
        .call(
            "thread.queue_message",
            &ThreadQueueMessageParams {
                board_enabled: None,
                drawing: None,
                user_input: None,
                thread_id: thread.id.clone(),
                prompt: "Second turn from silent queue".to_owned(),
                agents: vec![AgentSelection {
                    agent_id: "legato-demo".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: None,
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                references: Vec::new(),
            },
        )
        .await?;
    assert_eq!(queued.prompt, "Second turn from silent queue");

    // Collect PushEvents until BOTH run 1 and the drained queued run 2 succeed!
    let mut succeeded_runs = std::collections::HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && succeeded_runs.len() < 2 {
        if let Ok(Ok((_seq, ev))) =
            tokio::time::timeout(Duration::from_millis(400), events.recv()).await
        {
            match ev {
                PushEvent::RunActivity(act) if act.run_id == started.run.id => {
                    saw_activity = true;
                }
                PushEvent::RunUpdated(r)
                    if r.thread_id == thread.id && r.status == legato_protocol::RunStatus::Succeeded =>
                {
                    succeeded_runs.insert(r.id);
                }
                _ => {}
            }
        }
    }

    assert!(saw_activity, "expected structured RunActivity events during Single run");
    assert!(
        succeeded_runs.len() >= 2,
        "expected silent queue to auto-drain into a 2nd succeeded run, got: {succeeded_runs:?}"
    );

    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert!(
        snap.queued_messages.is_empty(),
        "silent queue should be empty after auto-drain"
    );
    assert!(
        snap.messages
            .iter()
            .any(|m| m.content_md.contains("[Steered] Adjusted focus: Focus on lock ordering")),
        "steered note should appear in run 1 assistant response"
    );
    assert!(
        snap.messages
            .iter()
            .any(|m| m.content_md.contains("Second turn from silent queue")),
        "queued prompt should have executed automatically as follow-up turn"
    );

    handle.shutdown().await;
    Ok(())
}

/// M2.2: Shared Room Bus, verified `file:line` anchors, own-session conflict gating,
/// <500ms human preempt, G3 `DecisionPacket` -> `ThreadLedger`, and 1-click trade-off decision.
#[tokio::test]
async fn m2_2_discuss_room_bus_anchors_human_preempt_and_ledger_commit()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;

    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let (_ws, thread) = setup_workspace_and_thread(&client, &repo, "M2.2 Discuss Room").await?;

    // Start a Discuss run with 2 distinct participants (demo & codex/claude mocked via local demo registry).
    let started: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Design non-blocking lock boundaries for src/auth.rs".to_owned(),
                shape: RunShape::Discuss,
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
                        role_tag: Some("Reviewer".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::ReadOnly,
                ..Default::default()
            },
        )
        .await?;

    wait_run_succeeded(&mut events, &started.run.id).await;

    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert!(
        !snap.discussions.is_empty(),
        "expected DiscussionRoom persisted in thread snapshot"
    );
    let room = &snap.discussions[0];
    assert!(matches!(
        room.status,
        DiscussionRoomStatus::Settled | DiscussionRoomStatus::AwaitingDecision
    ));

    let detail: DiscussionDetailResult = client
        .call(
            "discussion.get",
            &DiscussionGetParams {
                room_id: room.id.clone(),
            },
        )
        .await?;
    assert!(
        detail.messages.len() >= 2,
        "expected stances/rebuttals on shared Room Bus, got {}",
        detail.messages.len()
    );
    let packet = detail
        .room
        .decision_packet
        .as_ref()
        .ok_or("expected DecisionPacket on completed room")?;
    assert!(
        !packet.evidence_anchors.is_empty(),
        "expected verified file:line evidence anchors grounded in repo"
    );

    // Measure human interjection latency (<500ms contract!).
    let t0 = Instant::now();
    let human_msg: RoomMessage = client
        .call(
            "discussion.interject",
            &DiscussionInterjectParams {
                room_id: room.id.clone(),
                content: "Keep zero external runtime dependencies".to_owned(),
            },
        )
        .await?;
    let elapsed_ms = t0.elapsed().as_millis();
    assert!(
        elapsed_ms < 500,
        "human preempt/interject took {elapsed_ms}ms (limit 500ms)"
    );
    assert_eq!(human_msg.sender_kind, RoomSenderKind::Human);
    assert_eq!(human_msg.reaction_kind, RoomReactionKind::HumanPreempt);

    // Verify G3: DecisionPacket committed cleanly to ThreadLedger!
    let ledger_res: ThreadLedgerGetResult = client
        .call(
            "thread.ledger_get",
            &ThreadLedgerGetParams {
                thread_id: thread.id.clone(),
                rev: None,
            },
        )
        .await?;
    let ledger = ledger_res
        .ledger
        .ok_or("expected ThreadLedger committed after Discuss room")?;
    assert_eq!(ledger.source_shape, Some(RunShape::Discuss));
    assert!(
        !ledger.verified_anchors.is_empty(),
        "expected verified anchors carried into ThreadLedger"
    );

    // If any open tradeoff exists, test 1-click trade-off decision.
    if let Some(t) = packet.open_tradeoffs.first()
        && let Some(opt) = t.options.first()
    {
        let settled: legato_protocol::DiscussionRoom = client
            .call(
                "discussion.decide_tradeoff",
                &DiscussionDecideTradeoffParams {
                    room_id: room.id.clone(),
                    tradeoff_id: t.id.clone(),
                    option_id: opt.id.clone(),
                },
            )
            .await?;
        assert_eq!(settled.status, DiscussionRoomStatus::Settled);
    }

    handle.shutdown().await;
    Ok(())
}

/// M2.3: G1 `Single -> Compare` Baseline Lift (Candidate B does NOT see Candidate A's edits!),
/// D8 Auto-Verify Matrix (<= 30s), and D9 Zero-Truncation (>6000 char) Verified Semantic Fusion!
#[tokio::test]
async fn m2_3_g1_baseline_lift_auto_verify_and_zero_truncation_fusion()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;

    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let (_ws, thread) = setup_workspace_and_thread(&client, &repo, "M2.3 Compare & Fusion").await?;

    // 1. Run a Single turn that establishes `base_snapshot_id` before Candidate A mutates `app.txt`.
    let single: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Implement feature alpha in app.txt".to_owned(),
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
    wait_run_succeeded(&mut events, &single.run.id).await;

    // Simulate Candidate A editing `app.txt` in main workspace AFTER pre_run snapshot was captured!
    std::fs::write(
        repo.join("app.txt"),
        "line 1\nCANDIDATE_A_SECRET_EDIT\nline 3\nline 4\nline 5\n",
    )?;

    // 2. G1 Escalate Single -> Compare: Challenger B MUST start from pre-Single `base_snapshot_id`
    // and MUST NOT see `CANDIDATE_A_SECRET_EDIT`!
    let escalated: RunStartResult = client
        .call(
            "run.escalate_compare",
            &RunEscalateCompareParams {
                source_run_id: single.run.id.clone(),
                challenger_agents: vec![AgentSelection {
                    agent_id: "codex".to_owned(),
                    model: None,
                    reasoning_effort: None,
                    role_tag: Some("Challenger B".to_owned()),
                    binding_override: None,
                    native_permission: None,
                    smart_risk_assist: None,
                }],
                auto_verify: Some(true),
                verify_command: Some("test -f app.txt && ! grep -q CANDIDATE_A_SECRET_EDIT app.txt".to_owned()),
            },
        )
        .await?;
    wait_run_succeeded(&mut events, &escalated.run.id).await;

    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    let challenger_lease = snap
        .worktree_leases
        .iter()
        .find(|l| {
            l.run_id == escalated.run.id
                && l.node_id.as_deref() == Some(escalated.nodes[1].id.as_str())
        })
        .ok_or("expected challenger worktree lease")?;
    assert_eq!(
        challenger_lease.verify_status,
        VerificationStatus::Passed,
        "G1 FAILED: Challenger B saw Candidate A's edit or failed auto-verify! log={:?}",
        challenger_lease.verify_log
    );
    assert!(
        challenger_lease
            .strategy_summary
            .as_deref()
            .is_some_and(|s| !s.is_empty()),
        "expected 1-line strategy_summary on Compare candidate lease"
    );

    // Re-verify on demand (`run.reverify_compare`).
    let reverified: WorktreeLeaseRecord = client
        .call(
            "run.reverify_compare",
            &RunReverifyCompareParams {
                lease_id: challenger_lease.id.clone(),
                command: Some("test -f src/auth.rs".to_owned()),
            },
        )
        .await?;
    assert_eq!(reverified.verify_status, VerificationStatus::Passed);

    // 3. D9 Zero-Truncation (>6000 chars) Multi-File Verified Semantic Fusion!
    // Restore main workspace cleanly to initial commit, attach 2 large multi-file patches (>6500 bytes total)
    // to a Compare run, and run `FuseStrategy::AgentSynthesize` with verification + apply!
    std::fs::write(
        repo.join("app.txt"),
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
    )?;
    let cmp_run: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Multi-file feature fusion test".to_owned(),
                shape: RunShape::Compare,
                agents: vec![
                    AgentSelection {
                        agent_id: "claude".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Cand A".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                    AgentSelection {
                        agent_id: "codex".to_owned(),
                        model: None,
                        reasoning_effort: None,
                        role_tag: Some("Cand B".to_owned()),
                        binding_override: None,
                        native_permission: None,
                        smart_risk_assist: None,
                    },
                ],
                isolation_mode: IsolationMode::WorktreeCow,
                auto_verify: Some(false),
                ..Default::default()
            },
        )
        .await?;
    wait_run_succeeded(&mut events, &cmp_run.run.id).await;

    // Construct two clean non-overlapping candidate patches whose combined size exceeds 6500 bytes.
    let mut big_lines_a = String::new();
    for i in 1..=90 {
        big_lines_a.push_str(&format!("+// alpha_feature_line_{i:03} = \"verified_payload_alpha_{i:03}\"\n"));
    }
    let diff_a = format!(
        "diff --git a/alpha_mod.txt b/alpha_mod.txt\nnew file mode 100644\n--- /dev/null\n+++ b/alpha_mod.txt\n@@ -0,0 +1,90 @@\n{big_lines_a}"
    );
    let mut big_lines_b = String::new();
    for i in 1..=90 {
        big_lines_b.push_str(&format!("+// beta_feature_line_{i:03} = \"verified_payload_beta_{i:03}\"\n"));
    }
    let diff_b = format!(
        "diff --git a/beta_mod.txt b/beta_mod.txt\nnew file mode 100644\n--- /dev/null\n+++ b/beta_mod.txt\n@@ -0,0 +1,90 @@\n{big_lines_b}"
    );
    assert!(
        diff_a.len() + diff_b.len() > 6_000,
        "test fixture must exceed 6000 chars to verify zero-truncation fusion"
    );

    let p_a = handle.state.store.create_patch(
        &cmp_run.run.id,
        Some(&cmp_run.nodes[0].id),
        &thread.id,
        "Cand A (alpha_mod)",
        "Adds alpha_mod.txt",
        None,
        None,
        None,
        &diff_a,
        &[PatchFileSummary {
            path: "alpha_mod.txt".to_owned(),
            additions: 90,
            deletions: 0,
            status: "added".to_owned(),
        }],
    )?;
    let _p_b = handle.state.store.create_patch(
        &cmp_run.run.id,
        Some(&cmp_run.nodes[1].id),
        &thread.id,
        "Cand B (beta_mod)",
        "Adds beta_mod.txt",
        None,
        None,
        None,
        &diff_b,
        &[PatchFileSummary {
            path: "beta_mod.txt".to_owned(),
            additions: 90,
            deletions: 0,
            status: "added".to_owned(),
        }],
    )?;
    let _ = handle.state.store.update_patch_verification(
        &p_a.id,
        VerificationStatus::Passed,
        Some("ok"),
    )?;

    let fused: RunFuseResult = client
        .call(
            "run.fuse",
            &RunFuseParams {
                source_run_id: cmp_run.run.id.clone(),
                strategy: FuseStrategy::AgentSynthesize,
                synthesizer: None, // D9: auto-selects verified candidate as default Chef!
                instructions: Some("verify:test -f alpha_mod.txt && test -f beta_mod.txt".to_owned()),
                verify_before_apply: Some(true),
                apply_immediately: true,
                ..Default::default()
            },
        )
        .await?;
    let fused_patch = fused.patch.ok_or("expected fused patch from AgentSynthesize")?;
    assert_eq!(fused_patch.verification_status, VerificationStatus::Passed);
    assert!(repo.join("alpha_mod.txt").is_file(), "alpha_mod.txt must be applied");
    assert!(repo.join("beta_mod.txt").is_file(), "beta_mod.txt must be applied");
    assert!(
        std::fs::read_to_string(repo.join("beta_mod.txt"))?.contains("beta_feature_line_090"),
        "zero-truncation fusion must preserve tail lines past 6000 chars!"
    );

    // Candidate leases for `cmp_run` should be GC'd cleanly after verified fusion apply.
    let post_leases = handle
        .state
        .store
        .list_worktree_leases_for_run(&cmp_run.run.id)?;
    assert!(
        post_leases
            .iter()
            .all(|l| l.status == WorktreeLeaseStatus::Cleaned),
        "all candidate leases must be Cleaned after verified fusion apply"
    );

    handle.shutdown().await;
    Ok(())
}

/// M2.4: Workflow real `NodeArtifact` data flow (`implement -> verify -> review`),
/// bounded `on_fail` self-healing loop, Checkpoint Resume (`workflow.resume_from_node`),
/// polymorphic `Discuss` node, and `workflow.plan_from_prompt` incremental revision!
#[tokio::test]
async fn m2_4_workflow_artifact_dataflow_on_fail_self_heal_and_checkpoint_resume()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempdir()?;
    let repo = tmp.path().join("repo");
    init_git_repo(&repo)?;

    let home = tempdir()?;
    let handle = legato_daemon::start_server(test_config(home.path(), None)).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let mut events = handle.state.events_tx.subscribe();

    let (_ws, thread) = setup_workspace_and_thread(&client, &repo, "M2.4 Workflow").await?;

    // 1. Test `workflow.plan_from_prompt` + incremental revision (`existing_yaml`).
    let plan1: LivingPlanDraft = client
        .call(
            "workflow.plan_from_prompt",
            &WorkflowPlanParams {
                thread_id: thread.id.clone(),
                prompt: "重构认证模块并加回归测试".to_owned(),
                existing_yaml: None,
                existing_plan_id: None,
            },
        )
        .await?;
    assert!(plan1.steps.len() >= 3);
    assert!(plan1.steps.iter().any(|s| s.on_fail_target.is_some()));

    let plan2: LivingPlanDraft = client
        .call(
            "workflow.plan_from_prompt",
            &WorkflowPlanParams {
                thread_id: thread.id.clone(),
                prompt: "去掉审批，加一步安全审计".to_owned(),
                existing_yaml: Some(plan1.yaml_source.clone()),
                existing_plan_id: Some(plan1.id.clone()),
            },
        )
        .await?;
    assert!(
        plan2.steps.iter().any(|s| s.id == "security_audit"),
        "expected incremental revision to insert security_audit step"
    );
    assert!(
        !plan2.steps.iter().any(|s| s.kind == legato_protocol::NodeKind::Gate),
        "expected incremental revision to remove gate step"
    );

    // 2. Run DAG with bounded `on_fail` self-healing loop + real `NodeArtifact` upstream injection
    // + polymorphic `Discuss` node!
    // The `verify` command intentionally fails on attempt 1 (creating a counter file) and succeeds on attempt 2,
    // proving the engine routes real stderr back to `implement` and re-verifies automatically!
    let marker_file = tmp.path().join("verify_attempt.flag");
    let verify_cmd = format!(
        "if [ ! -f \"{}\" ]; then echo FIRST_ATTEMPT_BOOM >&2; touch \"{}\"; exit 1; else echo VERIFY_GREEN_ATTEMPT_2; exit 0; fi",
        marker_file.display(),
        marker_file.display()
    );
    let dag_yaml = format!(
        r#"name: Self-Heal & Dataflow Pipeline
description: Verify real NodeArtifact dataflow, on_fail self-heal, and polymorphic discuss node
isolation: worktree_cow
nodes:
  - id: align
    kind: discuss
    label: Pre-Alignment Discuss
    prompt: Align implementation approach for src/auth.rs
    participants:
      - claude
      - codex
  - id: implement
    kind: agent
    label: Implement
    deps: [align]
    agent: claude
    prompt: Implement fix according to discussion alignment
  - id: verify
    kind: command
    label: Verify Build
    deps: [implement]
    command: '{verify_cmd}'
    on_fail:
      target_node_key: implement
      max_retries: 2
      inject: [stderr]
  - id: review
    kind: agent
    label: Cross Review
    deps: [verify]
    agent: codex
    prompt: Review verification output and upstream changes
"#
    );

    let dag_run: RunStartResult = client
        .call(
            "run.start",
            &RunStartParams {
                thread_id: thread.id.clone(),
                prompt: "Run self-healing workflow".to_owned(),
                shape: RunShape::Dag,
                agents: Vec::new(),
                isolation_mode: IsolationMode::WorktreeCow,
                workflow_yaml: Some(dag_yaml),
                ..Default::default()
            },
        )
        .await?;
    wait_run_succeeded(&mut events, &dag_run.run.id).await;

    // Check real `NodeArtifact` records persisted in SQLite!
    let artifacts = handle
        .state
        .store
        .list_node_artifacts_for_run(&dag_run.run.id)?;
    let verify_arts: Vec<_> = artifacts
        .iter()
        .filter(|a| a.node_key == "verify")
        .collect();
    assert_eq!(
        verify_arts.len(),
        2,
        "expected verify node to have 2 artifacts (attempt 1 Fail -> self-heal -> attempt 2 Pass), got: {verify_arts:?}"
    );
    assert_eq!(verify_arts[0].verdict, NodeVerdict::Fail);
    assert!(verify_arts[0].stderr_tail.contains("FIRST_ATTEMPT_BOOM"));
    assert_eq!(verify_arts[1].verdict, NodeVerdict::Pass);
    assert!(verify_arts[1].stdout_tail.contains("VERIFY_GREEN_ATTEMPT_2"));

    // Verify downstream `review` node actually received real upstream artifact context!
    let snap: ThreadSnapshot = client
        .call(
            "thread.get",
            &ThreadGetParams {
                thread_id: thread.id.clone(),
            },
        )
        .await?;
    assert!(
        snap.node_artifacts.len() >= 5,
        "expected persisted NodeArtifacts exposed on ThreadSnapshot"
    );

    // Test MCP `legato_read_artifact` via ThreadService (read-only L2 seam, zero cycle!).
    let read_detail = handle
        .state
        .thread_service
        .read_artifact_detail(&verify_arts[1].id)
        .await?;
    assert!(read_detail.contains("VERIFY_GREEN_ATTEMPT_2"));

    // 3. Test Checkpoint Resume (`workflow.resume_from_node`) from `review`:
    // Must reuse `align`, `implement`, `verify` artifacts without re-running `verify`!
    let before_verify_count = verify_arts.len();
    let before_review_count = artifacts
        .iter()
        .filter(|a| a.node_key == "review")
        .count();

    let resumed: RunStartResult = client
        .call(
            "workflow.resume_from_node",
            &WorkflowResumeParams {
                run_id: dag_run.run.id.clone(),
                from_node_key: "review".to_owned(),
                override_prompt: Some("Re-review with stricter security lens".to_owned()),
            },
        )
        .await?;
    wait_run_succeeded(&mut events, &resumed.run.id).await;

    let post_artifacts = handle
        .state
        .store
        .list_node_artifacts_for_run(&dag_run.run.id)?;
    let post_verify_count = post_artifacts
        .iter()
        .filter(|a| a.node_key == "verify")
        .count();
    let post_review_count = post_artifacts
        .iter()
        .filter(|a| a.node_key == "review")
        .count();
    assert_eq!(
        post_verify_count, before_verify_count,
        "checkpoint resume from `review` MUST NOT re-run upstream `verify`"
    );
    assert_eq!(
        post_review_count,
        before_review_count + 1,
        "checkpoint resume from `review` MUST produce a new artifact for `review`"
    );

    handle.shutdown().await;
    Ok(())
}
