use std::time::Duration;

use legato_protocol::{ExecutionFailureKind, IsolationMode, RunShape, RunStatus, WorkspaceMode};
use tokio::sync::broadcast;

use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn limits(global_limit: u32, workspace_limit: u32) -> ConcurrencyLimits {
    ConcurrencyLimits {
        global_limit,
        workspace_limit,
    }
}

fn fixture() -> legato_db::DbResult<(Store, EventPublisher, String)> {
    let store = Store::open_in_memory()?;
    let publisher = EventPublisher::new(store.clone(), broadcast::channel(32).0);
    let workspace = store.create_workspace(
        "Admission",
        "/admission",
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    Ok((store, publisher, workspace.id))
}

fn queued(store: &Store, workspace: &str) -> legato_db::DbResult<Run> {
    let thread = store.create_thread(workspace, None, "queue", WorkspaceMode::Engineering)?;
    store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::ReadOnly,
        "test",
        None,
        None,
    )
}

#[tokio::test]
async fn persisted_limits_resize_both_pools_without_replacing_live_permits() -> TestResult {
    let dir = tempfile::tempdir()?;
    let config = Arc::new(OrchestrationStore::open(dir.path())?);
    let guard = Arc::new(ResourceGuardState::with_limits(Some(limits(3, 2))));
    let (store, publisher, ws) = fixture()?;
    let first = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let second = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let set = |value| {
        let guard = Arc::clone(&guard);
        let config = Arc::clone(&config);
        tokio::task::spawn_blocking(move || guard.persist_limits(&config, value))
    };
    set(limits(1, 1)).await??;
    assert!(set(limits(0, 0)).await?.is_err());
    assert!(set(limits(2, 3)).await?.is_err());
    assert_eq!(guard.snapshot().await.global_running, 2);
    let third = queued(&store, &ws)?;
    let mut pending = guard.request(&third, &ws, vec![], None).await;
    drop(first);
    guard.reconcile(&store, &publisher, None, || false).await;
    assert_eq!(
        pending.try_recv().err(),
        Some(oneshot::error::TryRecvError::Empty)
    );
    set(limits(3, 1)).await??;
    guard.reconcile(&store, &publisher, None, || false).await;
    assert_eq!(
        pending.try_recv().err(),
        Some(oneshot::error::TryRecvError::Empty)
    );
    set(limits(3, 2)).await??;
    guard.reconcile(&store, &publisher, None, || false).await;
    let admitted = pending.try_recv()?;
    assert_eq!(guard.snapshot().await.global_running, 2);
    drop((second, admitted));
    assert_eq!(guard.snapshot().await.global_running, 0);
    // A failed atomic write must leave the previous live and durable limits intact.
    std::fs::create_dir(dir.path().join("orchestration.tmp"))?;
    assert!(set(limits(1, 1)).await?.is_err());
    assert_eq!(config.concurrency_limits(), Some(limits(3, 2)));
    let snapshot = guard.snapshot().await;
    assert_eq!((snapshot.global_limit, snapshot.workspace_limit), (3, 2));
    let reopened = OrchestrationStore::open(dir.path())?;
    assert_eq!(reopened.concurrency_limits(), Some(limits(3, 2)));
    let restored = ResourceGuardState::with_limits(reopened.concurrency_limits())
        .snapshot()
        .await;
    assert_eq!((restored.global_limit, restored.workspace_limit), (3, 2));
    Ok(())
}

#[tokio::test]
async fn durable_queue_positions_advance_and_clear_without_blocking_other_workspaces() -> TestResult
{
    let (store, publisher, ws) = fixture()?;
    let mut events = publisher.subscribe_durable();
    let guard = ResourceGuardState::with_limits(Some(limits(2, 1)));
    let first = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let second = queued(&store, &ws)?;
    let third = queued(&store, &ws)?;
    let second_rx = guard.request(&second, &ws, vec![], None).await;
    let mut third_rx = guard.request(&third, &ws, vec![], None).await;
    guard.reconcile(&store, &publisher, None, || false).await;
    let run_events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|(_, ev)| matches!(ev, PushEvent::RunUpdated(_)))
        .collect();
    assert_eq!(run_events.len(), 2);
    for ((run, position), (seq, event)) in [(&second, 1), (&third, 2)].into_iter().zip(run_events) {
        assert!(seq > 0);
        let updated = store.get_run(&run.id)?;
        assert_eq!(updated.run_epoch, run.run_epoch + 1);
        assert_eq!(updated.status, RunStatus::Queued);
        assert_eq!(
            updated.waiting_reason,
            Some(RunWaitingReason::WaitingConcurrencySlot { position, limit: 1 })
        );
        assert_eq!(event, PushEvent::RunUpdated(updated));
    }
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(
        events.try_recv().is_err(),
        "unchanged positions must not churn epochs"
    );
    let other = store.create_workspace(
        "Other",
        "/other",
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let mut other_rx = guard
        .request(&queued(&store, &other.id)?, &other.id, vec![], None)
        .await;
    guard.reconcile(&store, &publisher, None, || false).await;
    let other_permit = other_rx.try_recv()?;
    drop(second_rx);
    let cancelled = store.update_run_status(&second.id, RunStatus::Cancelled, None, None, None)?;
    assert!(cancelled.waiting_reason.is_none());
    guard.reconcile(&store, &publisher, None, || false).await;
    assert_eq!(
        store.get_run(&third.id)?.waiting_reason,
        Some(RunWaitingReason::WaitingConcurrencySlot {
            position: 1,
            limit: 2
        })
    );
    drop(first);
    guard.reconcile(&store, &publisher, None, || true).await;
    assert!(third_rx.try_recv().is_err(), "drain cannot dispatch");
    guard.reconcile(&store, &publisher, None, || false).await;
    let third_permit = third_rx.try_recv()?;
    let running = store
        .transition_run_status_cas(
            &third.id,
            &[RunStatus::Queued],
            RunStatus::Running,
            None,
            None,
            None,
        )?
        .into_applied()
        .ok_or("expected queued run")?;
    assert!(running.waiting_reason.is_none());
    drop((third_permit, other_permit));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn expiry_respects_extended_holds_slot_deadlines_and_thread_cas() -> TestResult {
    let (store, publisher, ws) = fixture()?;
    let guard = ResourceGuardState::with_limits(Some(limits(1, 1)));
    let slots = SlotCooldownTracker::new();
    let key = "agent::gateway::provider";
    slots.record_failure(key, ExecutionFailureKind::Unavailable, "offline");
    let run = queued(&store, &ws)?;
    let owner = store.create_run(
        &run.thread_id,
        RunShape::Single,
        IsolationMode::ReadOnly,
        "other",
        None,
        None,
    )?;
    assert!(
        store
            .claim_thread_active_run(&run.thread_id, &owner.id)?
            .is_applied()
    );
    let now = chrono::Utc::now().timestamp_millis();
    for reset_at_ms in [now + 50_000, now + 40_000] {
        guard
            .register_rate_limit_hold(
                RateLimitHold {
                    slot_key: "other::gateway::provider".into(),
                    provider_id: Some("provider".into()),
                    reason: "quota".into(),
                    account_scoped: true,
                    reset_at_ms,
                    held_run_ids: vec![],
                },
                &publisher,
            )
            .await;
    }
    let mut rx = guard
        .request(&run, &ws, vec![key.into()], Some(&slots))
        .await;
    guard
        .reconcile(&store, &publisher, Some(&slots), || false)
        .await;
    let held = guard.active_holds().await;
    assert_eq!(held[0].reset_at_ms, now + 50_000);
    assert_eq!(held[0].held_run_ids, std::slice::from_ref(&run.id));
    assert_eq!(
        store.get_run(&run.id)?.waiting_reason,
        Some(RunWaitingReason::WaitingCooldown {
            slot_key: held[0].slot_key.clone(),
            reset_at_ms: now + 50_000
        })
    );
    guard
        .release_holds(&publisher, |h| h.reset_at_ms <= now + 50_000)
        .await;
    guard
        .reconcile(&store, &publisher, Some(&slots), || false)
        .await;
    assert!(
        matches!(store.get_run(&run.id)?.waiting_reason, Some(RunWaitingReason::WaitingCooldown {slot_key, ..}) if slot_key == key)
    );
    tokio::time::advance(Duration::from_secs(31)).await;
    guard
        .reconcile(&store, &publisher, Some(&slots), || false)
        .await;
    assert_eq!(
        rx.try_recv().err(),
        Some(oneshot::error::TryRecvError::Empty)
    );
    assert_eq!(guard.snapshot().await.global_running, 0);
    assert!(
        store
            .clear_thread_active_run_if(&run.thread_id, &owner.id)?
            .is_applied()
    );
    guard
        .reconcile(&store, &publisher, Some(&slots), || false)
        .await;
    let permit = rx.try_recv()?;
    assert_eq!(
        store.get_thread(&run.thread_id)?.active_run_id.as_deref(),
        Some(run.id.as_str())
    );
    guard
        .reconcile(&store, &publisher, Some(&slots), || false)
        .await;
    assert_eq!(guard.snapshot().await.global_running, 1);
    drop(permit);
    Ok(())
}

#[tokio::test]
async fn stale_queue_cannot_claim_a_cancelled_run_or_displace_the_reserved_thread() -> TestResult {
    let (store, publisher, ws) = fixture()?;
    let guard = ResourceGuardState::with_limits(Some(limits(1, 1)));
    let active = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let obsolete = queued(&store, &ws)?;
    let reserved = queued(&store, &ws)?;
    let thread = store
        .claim_thread_active_run(&reserved.thread_id, &reserved.id)?
        .into_applied()
        .ok_or("reserve thread")?;
    let mut old_rx = guard.request(&obsolete, &ws, vec![], None).await;
    let mut new_rx = guard.request(&reserved, &ws, vec![], None).await;
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(
        store
            .claim_queued_run(&obsolete.thread_id, &obsolete.id, obsolete.run_epoch)?
            .is_none()
    );
    store.update_run_status(&obsolete.id, RunStatus::Cancelled, None, None, None)?;
    drop(active);
    guard.reconcile(&store, &publisher, None, || false).await;
    assert_eq!(
        old_rx.try_recv().err(),
        Some(oneshot::error::TryRecvError::Closed)
    );
    assert!(
        store
            .get_thread(&obsolete.thread_id)?
            .active_run_id
            .is_none()
    );
    let permit = new_rx.try_recv()?;
    assert_eq!(
        store.get_thread(&reserved.thread_id)?.active_run_epoch,
        thread.active_run_epoch
    );
    drop(permit);
    Ok(())
}

#[tokio::test]
async fn fifo_handoff_uses_latest_generation_and_releases_abandoned_permits() -> TestResult {
    let (store, publisher, ws) = fixture()?;
    let guard = ResourceGuardState::with_limits(Some(limits(1, 1)));
    let active = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let first = queued(&store, &ws)?;
    let second = queued(&store, &ws)?;
    let first_rx = guard.request(&first, &ws, vec![], None).await;
    let mut second_rx = guard.request(&second, &ws, vec![], None).await;
    tokio::time::timeout(Duration::from_secs(1), guard.changed()).await?;
    guard.reconcile(&store, &publisher, None, || false).await;
    drop(active);
    tokio::time::timeout(Duration::from_secs(1), guard.changed()).await?;
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(second_rx.try_recv().is_err());
    assert_eq!(
        store.get_thread(&first.thread_id)?.active_run_id.as_deref(),
        Some(first.id.as_str())
    );
    assert_eq!(guard.snapshot().await.global_running, 1);
    store.update_run_status(&first.id, RunStatus::Cancelled, None, None, None)?;
    store.clear_thread_active_run_if(&first.thread_id, &first.id)?;
    drop(first_rx);
    tokio::time::timeout(Duration::from_secs(1), guard.changed()).await?;
    assert_eq!(guard.snapshot().await.global_running, 0);
    guard.reconcile(&store, &publisher, None, || false).await;
    let permit = second_rx.try_recv()?;
    assert_eq!(permit.epoch, second.run_epoch + 2);
    let started = store
        .start_queued_run(&second.id, permit.epoch)?
        .ok_or("latest generation")?;
    assert!(started.waiting_reason.is_none());
    assert_eq!(started.status, RunStatus::Running);
    Ok(())
}

#[tokio::test]
async fn cancelling_a_cooling_run_removes_hold_membership_without_lifting_the_hold() -> TestResult {
    let (store, publisher, ws) = fixture()?;
    let guard = ResourceGuardState::with_limits(Some(limits(1, 1)));
    let key = "cli::native_official";
    let run = queued(&store, &ws)?;
    guard
        .register_rate_limit_hold(
            RateLimitHold {
                slot_key: key.into(),
                provider_id: None,
                account_scoped: false,
                reason: "rate limit".into(),
                reset_at_ms: i64::MAX,
                held_run_ids: vec![],
            },
            &publisher,
        )
        .await;
    let rx = guard.request(&run, &ws, vec![key.into()], None).await;
    guard.reconcile(&store, &publisher, None, || false).await;
    assert_eq!(
        guard.active_holds().await[0].held_run_ids,
        std::slice::from_ref(&run.id)
    );
    store.update_run_status(&run.id, RunStatus::Cancelled, None, None, None)?;
    drop(rx);
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(guard.active_holds().await[0].held_run_ids.is_empty());
    let next = queued(&store, &ws)?;
    let mut ready = guard.request(&next, &ws, vec![key.into()], None).await;
    assert!(ready.try_recv().is_err());
    guard.release_holds(&publisher, |h| h.slot_key == key).await;
    guard.reconcile(&store, &publisher, None, || false).await;
    let _permit = ready.try_recv()?;
    assert_eq!(guard.snapshot().await.global_running, 1);
    Ok(())
}

#[tokio::test]
async fn cancelled_fusion_reservation_never_starts_or_claims_a_replacement_thread_owner()
-> TestResult {
    use super::super::fusion::reserve_fusion;

    let (store, publisher, ws) = fixture()?;
    let guard = ResourceGuardState::with_limits(Some(limits(1, 1)));
    let busy = guard
        .request(&queued(&store, &ws)?, &ws, vec![], None)
        .await
        .try_recv()?;
    let thread = store.create_thread(&ws, None, "fusion", WorkspaceMode::Engineering)?;
    let (fusion, node, owner) = reserve_fusion(&store, &thread.id, "legato-demo", None, "fuse")?;
    assert_eq!(owner.active_run_id.as_deref(), Some(fusion.id.as_str()));
    assert!(reserve_fusion(&store, &thread.id, "legato-demo", None, "duplicate").is_err());
    let waiting = guard.request(&fusion, &ws, vec![], None).await;
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(matches!(
        store.get_run(&fusion.id)?.waiting_reason,
        Some(RunWaitingReason::WaitingConcurrencySlot {
            position: 1,
            limit: 1
        })
    ));
    assert!(node.worktree_path.is_none());
    assert!(store.list_worktree_leases_for_run(&fusion.id)?.is_empty());
    assert!(
        store
            .transition_run_status_cas(
                &fusion.id,
                &[RunStatus::Queued],
                RunStatus::Cancelled,
                None,
                None,
                None
            )?
            .is_applied()
    );
    store.cancel_non_terminal_nodes_for_run(&fusion.id)?;
    assert!(
        store
            .clear_thread_active_run_if(&thread.id, &fusion.id)?
            .is_applied()
    );
    let (replacement, _, _) = reserve_fusion(&store, &thread.id, "legato-demo", None, "restart")?;
    let mut pending = guard.request(&replacement, &ws, vec![], None).await;
    drop(busy);
    guard.reconcile(&store, &publisher, None, || false).await;
    assert!(waiting.await.is_err());
    let permits = pending.try_recv()?;
    assert!(
        store
            .start_queued_run(&replacement.id, permits.epoch)?
            .is_some()
    );
    assert_eq!(store.get_run(&fusion.id)?.status, RunStatus::Cancelled);
    assert_eq!(
        store.get_thread(&thread.id)?.active_run_id,
        Some(replacement.id)
    );
    assert!(store.list_worktree_leases_for_run(&fusion.id)?.is_empty());
    Ok(())
}
