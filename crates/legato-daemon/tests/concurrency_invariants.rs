//! Deterministic Rust concurrency regression tests mirroring all 3 Quint specifications:
//! 1. `docs/specs/run_scheduler_handoff.qnt`
//! 2. `docs/specs/compare_worktree_lease.qnt`
//! 3. `docs/specs/attention_bus_outbox.qnt`

use legato_daemon::test_support::{AttentionBus, EventPublisher};
use legato_db::{BeginResolveOutcome, CasOutcome, NewAttentionItem, Store};
use legato_protocol::{
    AttentionDecisionAction, AttentionKind, AttentionOption, AttentionResolveParams,
    AttentionStatus, AttentionSummaryState, IsolationMode, NodeKind, NodeStatus, NoteDeliveryMode,
    RunShape, RunStatus, VerificationStatus, WorkspaceMode, WorktreeLeaseStatus,
};
use tempfile::TempDir;

fn open_test_store() -> Result<(TempDir, Store, String, String), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let store = Store::open(tmp.path().join("legato.sqlite")).map_err(|e| e.to_string())?;
    let ws = store
        .create_workspace(
            "ConcurWS",
            &tmp.path().display().to_string(),
            WorkspaceMode::Engineering,
            IsolationMode::WorktreeCow,
        )
        .map_err(|e| e.to_string())?;
    let thr = store
        .create_thread(&ws.id, None, "ConcurThread", WorkspaceMode::Engineering)
        .map_err(|e| e.to_string())?;
    Ok((tmp, store, ws.id, thr.id))
}

#[test]
fn quint_run_scheduler_handoff_no_dual_active_run_and_stale_attempt_rejected() -> Result<(), String>
{
    let (_tmp, store, _ws_id, tid) = open_test_store()?;
    let r1 = store
        .create_run(
            &tid,
            RunShape::Single,
            IsolationMode::DirectSnapshot,
            "turn 1",
            Some("claude"),
            None,
        )
        .map_err(|e| e.to_string())?;
    let r2 = store
        .create_run(
            &tid,
            RunShape::Single,
            IsolationMode::DirectSnapshot,
            "turn 2",
            Some("codex"),
            None,
        )
        .map_err(|e| e.to_string())?;

    // Invariant `NoDualActiveRun`: r1 claims thread; concurrent r2 claim MUST return Stale.
    let claim1 = store
        .claim_thread_active_run(&tid, &r1.id)
        .map_err(|e| e.to_string())?;
    assert!(claim1.is_applied(), "r1 must claim idle thread");

    let claim2 = store
        .claim_thread_active_run(&tid, &r2.id)
        .map_err(|e| e.to_string())?;
    assert!(
        matches!(claim2, CasOutcome::Stale { .. }),
        "r2 must NOT clobber r1 active ownership"
    );

    // Non-owner r2 clearing active_run_id MUST return Stale and leave r1 intact.
    let bad_clear = store
        .clear_thread_active_run_if(&tid, &r2.id)
        .map_err(|e| e.to_string())?;
    assert!(matches!(bad_clear, CasOutcome::Stale { .. }));
    assert_eq!(
        store.get_thread(&tid).map_err(|e| e.to_string())?.active_run_id.as_deref(),
        Some(r1.id.as_str())
    );

    // Transition r1 to Running -> Cancelled, and verify late Succeeded write is REJECTED (`CancelledIsTerminal`).
    let running = store
        .transition_run_status_cas(&r1.id, &[RunStatus::Queued], RunStatus::Running, None, None, None)
        .map_err(|e| e.to_string())?;
    assert!(running.is_applied());

    let node = store
        .create_run_node(&r1.id, "main", NodeKind::Agent, "Claude", Some("claude"), None, &[], None)
        .map_err(|e| e.to_string())?;
    let stale_epoch = node.attempt_epoch;

    // Failover bumps attempt_epoch; stale attempt 1 MUST NOT commit (`StaleAttemptNeverCommits`).
    let advanced = store
        .advance_node_attempt_epoch(&node.id)
        .map_err(|e| e.to_string())?;
    assert_eq!(advanced.attempt_epoch, stale_epoch + 1);

    let stale_commit = store
        .update_run_node_if_epoch(
            &node.id,
            stale_epoch,
            NodeStatus::Succeeded,
            Some("late stale output"),
            Some(0),
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(matches!(stale_commit, CasOutcome::Stale { .. }));

    // Cancel r1 -> fences node & clears owner; late Succeeded on r1 MUST be rejected.
    let cancelled = store
        .transition_run_status_cas(
            &r1.id,
            &[RunStatus::Queued, RunStatus::Running, RunStatus::WaitingApproval],
            RunStatus::Cancelled,
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(cancelled.is_applied());
    let _ = store
        .cancel_non_terminal_nodes_for_run(&r1.id)
        .map_err(|e| e.to_string())?;
    let cleared = store
        .clear_thread_active_run_if(&tid, &r1.id)
        .map_err(|e| e.to_string())?;
    assert!(cleared.is_applied());

    let late_success = store
        .transition_run_status_cas(
            &r1.id,
            &[RunStatus::Queued, RunStatus::Running, RunStatus::WaitingApproval],
            RunStatus::Succeeded,
            Some("ghost completion"),
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(
        matches!(late_success, CasOutcome::Stale { .. }),
        "terminal Cancelled run must never flip to Succeeded"
    );
    assert_eq!(
        store.get_run(&r1.id).map_err(|e| e.to_string())?.status,
        RunStatus::Cancelled
    );

    // Late node write using attempt 2 epoch after cancellation MUST also be rejected.
    let late_node = store
        .update_run_node_if_epoch(
            &node.id,
            advanced.attempt_epoch,
            NodeStatus::Succeeded,
            Some("ghost node output"),
            Some(0),
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
    assert!(matches!(late_node, CasOutcome::Stale { .. }));

    // Now owner released -> r2 can claim cleanly (`QueueDrainsOnlyOnOwnerRelease`).
    let claim2_after = store
        .claim_thread_active_run(&tid, &r2.id)
        .map_err(|e| e.to_string())?;
    assert!(claim2_after.is_applied());
    Ok(())
}

#[test]
fn quint_compare_worktree_lease_fenced_verify_protected_park_and_single_winner()
-> Result<(), String> {
    let (_tmp, store, _ws_id, tid) = open_test_store()?;
    let run = store
        .create_run(
            &tid,
            RunShape::Compare,
            IsolationMode::WorktreeCow,
            "compare A vs B",
            Some("claude"),
            None,
        )
        .map_err(|e| e.to_string())?;

    let l1 = store
        .create_worktree_lease(&tid, &run.id, None, "/repo", "/wt/a", Some("HEAD"), None)
        .map_err(|e| e.to_string())?;
    let l2 = store
        .create_worktree_lease(&tid, &run.id, None, "/repo", "/wt/b", Some("HEAD"), None)
        .map_err(|e| e.to_string())?;

    let verify_epoch_l1 = l1.lease_epoch;
    let l1_await = store
        .transition_worktree_lease_cas(
            &l1.id,
            Some(verify_epoch_l1),
            &[WorktreeLeaseStatus::Running],
            WorktreeLeaseStatus::AwaitingDecision,
        )
        .map_err(|e| e.to_string())?
        .into_applied()
        .ok_or_else(|| "l1 should reach AwaitingDecision".to_owned())?;
    let l2_await = store
        .transition_worktree_lease_cas(
            &l2.id,
            Some(l2.lease_epoch),
            &[WorktreeLeaseStatus::Running],
            WorktreeLeaseStatus::AwaitingDecision,
        )
        .map_err(|e| e.to_string())?
        .into_applied()
        .ok_or_else(|| "l2 should reach AwaitingDecision".to_owned())?;

    // Park l2 in discussion -> cleanup reaper (`allowed_from = Running | AwaitingDecision`) MUST NOT reap it (`ParkedOrFusingNeverReaped`).
    let l2_parked = store
        .transition_worktree_lease_cas(
            &l2.id,
            Some(l2_await.lease_epoch),
            &[WorktreeLeaseStatus::AwaitingDecision],
            WorktreeLeaseStatus::ParkedInDiscuss,
        )
        .map_err(|e| e.to_string())?
        .into_applied()
        .ok_or_else(|| "l2 should park in discuss".to_owned())?;
    let bad_reap = store
        .transition_worktree_lease_cas(
            &l2.id,
            Some(l2_parked.lease_epoch),
            &[WorktreeLeaseStatus::Running, WorktreeLeaseStatus::AwaitingDecision],
            WorktreeLeaseStatus::Discarded,
        )
        .map_err(|e| e.to_string())?;
    assert!(matches!(bad_reap, CasOutcome::Stale { .. }));

    // Adopt l1 -> SingleWinnerApplied: adopting l2 afterwards MUST return Stale!
    let l1_adopted = store
        .transition_worktree_lease_cas(
            &l1.id,
            Some(l1_await.lease_epoch),
            &[WorktreeLeaseStatus::AwaitingDecision],
            WorktreeLeaseStatus::Adopted,
        )
        .map_err(|e| e.to_string())?;
    assert!(l1_adopted.is_applied());

    let l2_fusing = store
        .transition_worktree_lease_cas(
            &l2.id,
            Some(l2_parked.lease_epoch),
            &[WorktreeLeaseStatus::ParkedInDiscuss],
            WorktreeLeaseStatus::Fusing,
        )
        .map_err(|e| e.to_string())?
        .into_applied()
        .ok_or_else(|| "l2 should enter Fusing".to_owned())?;
    let second_adopt = store
        .transition_worktree_lease_cas(
            &l2.id,
            Some(l2_fusing.lease_epoch),
            &[WorktreeLeaseStatus::Fusing, WorktreeLeaseStatus::AwaitingDecision],
            WorktreeLeaseStatus::Adopted,
        )
        .map_err(|e| e.to_string())?;
    assert!(
        matches!(second_adopt, CasOutcome::Stale { .. }),
        "SingleWinnerApplied: second lease in same Compare run must NOT be Adopted"
    );

    // Late 30s background verification from epoch 1 MUST return Stale on Adopted l1 (`NoVerifyWriteAfterTerminal`).
    let stale_verify = store
        .update_worktree_lease_verify_if_epoch(
            &l1.id,
            verify_epoch_l1,
            VerificationStatus::Passed,
            Some("cargo test"),
            Some("late output"),
        )
        .map_err(|e| e.to_string())?;
    assert!(matches!(stale_verify, CasOutcome::Stale { .. }));
    assert_eq!(
        store.get_worktree_lease(&l1.id).map_err(|e| e.to_string())?.verify_status,
        VerificationStatus::Pending
    );
    Ok(())
}

#[test]
fn quint_attention_bus_outbox_idempotent_and_delivery_ack_before_resolved() -> Result<(), String> {
    let (_tmp, store, ws_id, tid) = open_test_store()?;
    let run = store
        .create_run(
            &tid,
            RunShape::Single,
            IsolationMode::DirectSnapshot,
            "run test",
            Some("claude"),
            None,
        )
        .map_err(|e| e.to_string())?;
    let (tx, _rx) = tokio::sync::broadcast::channel(64);
    let publisher = EventPublisher::new(store.clone(), tx);
    let bus = AttentionBus::new(store.clone(), publisher);

    let item = bus
        .raise(NewAttentionItem {
            kind: AttentionKind::Permission,
            workspace_id: ws_id,
            workspace_name: "ConcurWS".to_owned(),
            thread_id: tid,
            thread_title: "ConcurThread".to_owned(),
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: Some("claude".to_owned()),
            slot_key: None,
            slot_label: None,
            group_key: Some(run.id.clone()),
            title: "Run cargo test?".to_owned(),
            question: "Allow running cargo test?".to_owned(),
            consequence: "Executes unit tests".to_owned(),
            evidence_json: "{}".to_owned(),
            options: vec![AttentionOption {
                id: "allow".to_owned(),
                label: "Allow".to_owned(),
                description: None,
                action: Some("allow".to_owned()),
                high_impact: false,
            }],
            original_input: "run tests".to_owned(),
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: None,
        })
        .map_err(|e| e.to_string())?;

    let req1 = AttentionResolveParams {
        item_id: item.id.clone(),
        expected_version: item.version,
        client_request_id: "req-idem-1".to_owned(),
        action: AttentionDecisionAction::Allow,
        selected_option_ids: vec!["allow".to_owned()],
        answer_text: None,
        note: None,
        chosen_node_id: None,
        decided_by: None,
        command_override: None,
        exit_plan_action: None,
    };

    // First begin_attention_resolve puts item in Delivering (NOT yet Resolved -> DeliveryAckBeforeResolved).
    let outbox_id = match store
        .begin_attention_resolve(&req1, NoteDeliveryMode::None)
        .map_err(|e| e.to_string())?
    {
        BeginResolveOutcome::Accepted { item: delivering, outbox_id, .. } => {
            assert_eq!(delivering.status, AttentionStatus::AwaitingDelivery);
            outbox_id
        }
        other => return Err(format!("expected Accepted, got {other:?}")),
    };

    // Replay same client_request_id MUST return IdempotentReplay without bumping version.
    match store
        .begin_attention_resolve(&req1, NoteDeliveryMode::None)
        .map_err(|e| e.to_string())?
    {
        BeginResolveOutcome::IdempotentReplay { item: replay, .. } => {
            assert_eq!(replay.status, AttentionStatus::AwaitingDelivery);
        }
        other => return Err(format!("expected IdempotentReplay, got {other:?}")),
    }

    // Complete delivery -> item atomically reaches Resolved.
    let resolved = store
        .mark_outbox_delivered(&outbox_id, &item.id)
        .map_err(|e| e.to_string())?;
    assert_eq!(resolved.status, AttentionStatus::Resolved);

    // Different client_request_id on already-Resolved item MUST Conflict (`AtMostOnceTerminal`).
    let req2 = AttentionResolveParams {
        item_id: item.id.clone(),
        expected_version: resolved.version,
        client_request_id: "req-conflict-2".to_owned(),
        action: AttentionDecisionAction::Deny,
        selected_option_ids: Vec::new(),
        answer_text: None,
        note: None,
        chosen_node_id: None,
        decided_by: None,
        command_override: None,
        exit_plan_action: None,
    };
    match store
        .begin_attention_resolve(&req2, NoteDeliveryMode::None)
        .map_err(|e| e.to_string())?
    {
        BeginResolveOutcome::Conflict { latest_item } => {
            assert_eq!(latest_item.status, AttentionStatus::Resolved);
        }
        other => return Err(format!("expected Conflict on resolved item, got {other:?}")),
    }
    Ok(())
}
