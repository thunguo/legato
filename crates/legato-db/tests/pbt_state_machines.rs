//! Property-based tests (Suite #5) driving real SQLite CAS transitions across random
//! interleaved operations and asserting all Quint safety invariants on real storage.

use std::collections::HashSet;

use legato_db::{CasOutcome, Store};
use legato_protocol::{
    IsolationMode, NodeKind, NodeStatus, RunShape, RunStatus, VerificationStatus, WorkspaceMode,
    WorktreeLeaseStatus,
};
use proptest::prelude::*;
use tempfile::TempDir;

fn pbt_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    ProptestConfig {
        cases,
        ..ProptestConfig::default()
    }
}

#[derive(Debug, Clone)]
enum RunOp {
    ClaimThread(usize),
    ClearThread(usize),
    StartRunning(usize),
    CancelRun(usize),
    SucceedRun(usize),
    FailRun(usize),
    BumpNodeEpoch,
    CommitNodeAtEpoch(i64, bool),
}

#[derive(Debug, Clone)]
enum LeaseOp {
    FinishToAwaiting(usize),
    ParkInDiscuss(usize),
    EnterFusing(usize),
    Adopt(usize),
    Reap(usize),
    BackgroundVerify { lease_idx: usize, epoch: i64 },
}

fn arb_run_op() -> impl Strategy<Value = RunOp> {
    prop_oneof![
        (0usize..3usize).prop_map(RunOp::ClaimThread),
        (0usize..3usize).prop_map(RunOp::ClearThread),
        (0usize..3usize).prop_map(RunOp::StartRunning),
        (0usize..3usize).prop_map(RunOp::CancelRun),
        (0usize..3usize).prop_map(RunOp::SucceedRun),
        (0usize..3usize).prop_map(RunOp::FailRun),
        Just(RunOp::BumpNodeEpoch),
        (1i64..=5i64, any::<bool>()).prop_map(|(ep, ok)| RunOp::CommitNodeAtEpoch(ep, ok)),
    ]
}

fn arb_lease_op() -> impl Strategy<Value = LeaseOp> {
    prop_oneof![
        (0usize..3usize).prop_map(LeaseOp::FinishToAwaiting),
        (0usize..3usize).prop_map(LeaseOp::ParkInDiscuss),
        (0usize..3usize).prop_map(LeaseOp::EnterFusing),
        (0usize..3usize).prop_map(LeaseOp::Adopt),
        (0usize..3usize).prop_map(LeaseOp::Reap),
        (0usize..3usize, 1i64..=5i64).prop_map(|(lease_idx, epoch)| LeaseOp::BackgroundVerify {
            lease_idx,
            epoch,
        }),
    ]
}

proptest! {
    #![proptest_config(pbt_config())]

    #[test]
    fn sqlite_run_and_thread_cas_preserve_quint_invariants(
        ops in prop::collection::vec(arb_run_op(), 5..35)
    ) {
        let tmp = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let store = Store::open(tmp.path().join("pbt.sqlite"))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let ws = store
            .create_workspace(
                "WS",
                &tmp.path().display().to_string(),
                WorkspaceMode::Engineering,
                IsolationMode::DirectSnapshot,
            )
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let thr = store
            .create_thread(&ws.id, None, "T", WorkspaceMode::Engineering)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        let mut run_ids = Vec::new();
        for i in 0..3 {
            let r = store
                .create_run(
                    &thr.id,
                    RunShape::Single,
                    IsolationMode::DirectSnapshot,
                    &format!("p{i}"),
                    Some("claude"),
                    None,
                )
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            run_ids.push(r.id);
        }
        let node = store
            .create_run_node(&run_ids[0], "main", NodeKind::Agent, "Main", Some("claude"), None, &[], None)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        let mut prev_thread_epoch = thr.active_run_epoch;
        let mut terminal_statuses: HashSet<(String, RunStatus)> = HashSet::new();
        let mut current_node_epoch = node.attempt_epoch;

        for op in ops {
            match op {
                RunOp::ClaimThread(idx) => {
                    let before = store.get_thread(&thr.id).map_err(|e| TestCaseError::fail(e.to_string()))?;
                    let res = store
                        .claim_thread_active_run(&thr.id, &run_ids[idx])
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    if before.active_run_id.is_some() {
                        prop_assert!(!res.is_applied(), "expected Stale on busy thread claim");
                    } else if let CasOutcome::Applied(t) = res {
                        prop_assert_eq!(t.active_run_id.as_deref(), Some(run_ids[idx].as_str()));
                        prop_assert!(t.active_run_epoch > prev_thread_epoch);
                        prev_thread_epoch = t.active_run_epoch;
                    }
                }
                RunOp::ClearThread(idx) => {
                    let before = store.get_thread(&thr.id).map_err(|e| TestCaseError::fail(e.to_string()))?;
                    let res = store
                        .clear_thread_active_run_if(&thr.id, &run_ids[idx])
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    if before.active_run_id.as_deref() != Some(run_ids[idx].as_str()) {
                        prop_assert!(!res.is_applied(), "expected Stale on non-owner clear");
                    } else if let CasOutcome::Applied(t) = res {
                        prop_assert!(t.active_run_id.is_none());
                        prop_assert!(t.active_run_epoch > prev_thread_epoch);
                        prev_thread_epoch = t.active_run_epoch;
                    }
                }
                RunOp::StartRunning(idx) => {
                    let _ = store
                        .transition_run_status_cas(&run_ids[idx], &[RunStatus::Queued], RunStatus::Running, None, None, None)
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                }
                RunOp::CancelRun(idx) => {
                    if let CasOutcome::Applied(r) = store
                        .transition_run_status_cas(
                            &run_ids[idx],
                            &[RunStatus::Queued, RunStatus::Running, RunStatus::WaitingApproval],
                            RunStatus::Cancelled,
                            None,
                            None,
                            None,
                        )
                        .map_err(|e| TestCaseError::fail(e.to_string()))?
                    {
                        terminal_statuses.insert((r.id.clone(), r.status));
                        if idx == 0 {
                            let _ = store.cancel_non_terminal_nodes_for_run(&r.id);
                            current_node_epoch = store
                                .get_run_node(&node.id)
                                .map_err(|e| TestCaseError::fail(e.to_string()))?
                                .attempt_epoch;
                        }
                    }
                }
                RunOp::SucceedRun(idx) => {
                    if let CasOutcome::Applied(r) = store
                        .transition_run_status_cas(
                            &run_ids[idx],
                            &[RunStatus::Queued, RunStatus::Running],
                            RunStatus::Succeeded,
                            Some("ok"),
                            None,
                            None,
                        )
                        .map_err(|e| TestCaseError::fail(e.to_string()))?
                    {
                        terminal_statuses.insert((r.id, r.status));
                    }
                }
                RunOp::FailRun(idx) => {
                    if let CasOutcome::Applied(r) = store
                        .transition_run_status_cas(
                            &run_ids[idx],
                            &[RunStatus::Queued, RunStatus::Running],
                            RunStatus::Failed,
                            None,
                            Some("ERR"),
                            Some("boom"),
                        )
                        .map_err(|e| TestCaseError::fail(e.to_string()))?
                    {
                        terminal_statuses.insert((r.id, r.status));
                    }
                }
                RunOp::BumpNodeEpoch => {
                    let adv = store
                        .advance_node_attempt_epoch(&node.id)
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    prop_assert_eq!(adv.attempt_epoch, current_node_epoch + 1);
                    current_node_epoch = adv.attempt_epoch;
                }
                RunOp::CommitNodeAtEpoch(ep, ok) => {
                    let next = if ok { NodeStatus::Succeeded } else { NodeStatus::Failed };
                    let res = store
                        .update_run_node_if_epoch(&node.id, ep, next, Some("out"), None, None, None, None)
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    if ep != current_node_epoch {
                        prop_assert!(
                            matches!(res, CasOutcome::Stale { .. }),
                            "stale epoch {} must never commit when current epoch is {}",
                            ep,
                            current_node_epoch
                        );
                    }
                }
            }

            // Invariant check after every single step: terminal runs NEVER mutate status!
            for (rid, term_status) in &terminal_statuses {
                let latest = store.get_run(rid).map_err(|e| TestCaseError::fail(e.to_string()))?;
                prop_assert_eq!(latest.status, *term_status);
            }
        }
    }

    #[test]
    fn sqlite_worktree_lease_cas_preserves_single_winner_and_verify_fence(
        ops in prop::collection::vec(arb_lease_op(), 5..35)
    ) {
        let tmp = TempDir::new().map_err(|e| TestCaseError::fail(e.to_string()))?;
        let store = Store::open(tmp.path().join("leases.sqlite"))
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let ws = store
            .create_workspace(
                "WS",
                &tmp.path().display().to_string(),
                WorkspaceMode::Engineering,
                IsolationMode::WorktreeCow,
            )
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let thr = store
            .create_thread(&ws.id, None, "T", WorkspaceMode::Engineering)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        let run = store
            .create_run(
                &thr.id,
                RunShape::Compare,
                IsolationMode::WorktreeCow,
                "compare",
                Some("claude"),
                None,
            )
            .map_err(|e| TestCaseError::fail(e.to_string()))?;

        let mut leases = Vec::new();
        for i in 0..3 {
            let l = store
                .create_worktree_lease(
                    &thr.id,
                    &run.id,
                    None,
                    "/repo",
                    &format!("/wt/{i}"),
                    Some("HEAD"),
                    None,
                )
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            leases.push(l.id);
        }

        for op in ops {
            match op {
                LeaseOp::FinishToAwaiting(i) => {
                    let _ = store.transition_worktree_lease_cas(
                        &leases[i],
                        None,
                        &[WorktreeLeaseStatus::Running],
                        WorktreeLeaseStatus::AwaitingDecision,
                    );
                }
                LeaseOp::ParkInDiscuss(i) => {
                    let _ = store.transition_worktree_lease_cas(
                        &leases[i],
                        None,
                        &[WorktreeLeaseStatus::AwaitingDecision],
                        WorktreeLeaseStatus::ParkedInDiscuss,
                    );
                }
                LeaseOp::EnterFusing(i) => {
                    let _ = store.transition_worktree_lease_cas(
                        &leases[i],
                        None,
                        &[
                            WorktreeLeaseStatus::AwaitingDecision,
                            WorktreeLeaseStatus::ParkedInDiscuss,
                        ],
                        WorktreeLeaseStatus::Fusing,
                    );
                }
                LeaseOp::Adopt(i) => {
                    let _ = store.transition_worktree_lease_cas(
                        &leases[i],
                        None,
                        &[
                            WorktreeLeaseStatus::AwaitingDecision,
                            WorktreeLeaseStatus::Fusing,
                        ],
                        WorktreeLeaseStatus::Adopted,
                    );
                }
                LeaseOp::Reap(i) => {
                    let before = store
                        .get_worktree_lease(&leases[i])
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    let res = store
                        .transition_worktree_lease_cas(
                            &leases[i],
                            None,
                            &[
                                WorktreeLeaseStatus::Running,
                                WorktreeLeaseStatus::AwaitingDecision,
                            ],
                            WorktreeLeaseStatus::Discarded,
                        )
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    if matches!(
                        before.status,
                        WorktreeLeaseStatus::ParkedInDiscuss | WorktreeLeaseStatus::Fusing
                    ) {
                        prop_assert!(
                            matches!(res, CasOutcome::Stale { .. }),
                            "ParkedInDiscuss/Fusing lease must NEVER be reaped"
                        );
                    }
                }
                LeaseOp::BackgroundVerify { lease_idx, epoch } => {
                    let before = store
                        .get_worktree_lease(&leases[lease_idx])
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    let res = store
                        .update_worktree_lease_verify_if_epoch(
                            &leases[lease_idx],
                            epoch,
                            VerificationStatus::Passed,
                            Some("cargo check"),
                            Some("ok"),
                        )
                        .map_err(|e| TestCaseError::fail(e.to_string()))?;
                    if before.status.is_terminal() || before.lease_epoch != epoch {
                        prop_assert!(
                            matches!(res, CasOutcome::Stale { .. }),
                            "verify write must NEVER succeed on terminal lease or stale epoch"
                        );
                    }
                }
            }

            // Invariant `SingleWinnerApplied`: at most one Adopted lease in the run!
            let all = store
                .list_worktree_leases_for_run(&run.id)
                .map_err(|e| TestCaseError::fail(e.to_string()))?;
            let adopted_count = all
                .iter()
                .filter(|l| l.status == WorktreeLeaseStatus::Adopted)
                .count();
            prop_assert!(
                adopted_count <= 1,
                "SingleWinnerApplied violated: {} leases adopted",
                adopted_count
            );
        }
    }
}
