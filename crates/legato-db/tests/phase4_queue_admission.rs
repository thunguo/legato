use legato_db::{CasOutcome, Store};
use legato_protocol::{IsolationMode, Run, RunShape, RunStatus, RunWaitingReason, WorkspaceMode};
use serde_json::json;

#[test]
fn queue_migration_preserves_runs_and_fences_late_position_updates()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("queue.sqlite");
    let store = Store::open(&path)?;
    let ws = store.create_workspace(
        "queue",
        "/queue",
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let thread = store.create_thread(&ws.id, None, "queue", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::ReadOnly,
        "queued prompt",
        None,
        None,
    )?;
    drop(store);
    rusqlite::Connection::open(&path)?
        .execute("ALTER TABLE runs DROP COLUMN waiting_reason_json", [])?;
    let migrated = Store::open(&path)?;
    assert_eq!(migrated.get_run(&run.id)?, run);
    let mut legacy = serde_json::to_value(&run)?;
    legacy
        .as_object_mut()
        .ok_or("run must be an object")?
        .remove("waiting_reason");
    assert_eq!(serde_json::from_value::<Run>(legacy)?, run);
    let reason = RunWaitingReason::WaitingConcurrencySlot {
        position: 2,
        limit: 3,
    };
    assert_eq!(
        serde_json::to_value(&reason)?,
        json!({"kind":"waiting_concurrency_slot","position":2,"limit":3})
    );
    let waiting = migrated
        .set_queued_run_reason(&run.id, run.run_epoch, &reason)?
        .ok_or("expected updated row")?;
    drop(migrated);
    let reopened = Store::open(&path)?;
    assert_eq!(
        reopened.list_runs(&thread.id)?,
        std::slice::from_ref(&waiting)
    );
    assert!(
        reopened
            .set_queued_run_reason(&run.id, run.run_epoch, &reason)?
            .is_none()
    );
    assert!(
        reopened
            .claim_queued_run(&thread.id, &run.id, run.run_epoch)?
            .is_none()
    );
    assert!(reopened.get_thread(&thread.id)?.active_run_id.is_none());
    assert!(matches!(
        reopened.claim_queued_run(&thread.id, &run.id, waiting.run_epoch)?,
        Some(CasOutcome::Applied(_))
    ));
    let running = reopened
        .transition_run_status_cas(
            &run.id,
            &[RunStatus::Queued],
            RunStatus::Running,
            None,
            None,
            None,
        )?
        .into_applied()
        .ok_or("queue wake")?;
    assert_eq!(running.waiting_reason, None);
    assert!(
        reopened
            .set_queued_run_reason(&run.id, running.run_epoch, &reason)?
            .is_none()
    );
    assert!(
        reopened
            .claim_queued_run(&thread.id, &run.id, running.run_epoch)?
            .is_none()
    );
    Ok(())
}

#[test]
fn workflow_queue_claim_rolls_back_on_conflict_and_start_checks_both_fences()
-> Result<(), Box<dyn std::error::Error>> {
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "queue",
        "/queue",
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let thread = store.create_thread(&ws.id, None, "workflow", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Dag,
        IsolationMode::ReadOnly,
        "resume",
        None,
        None,
    )?;
    let failed = store.update_run_status(
        &run.id,
        RunStatus::Failed,
        None,
        Some("FAILED"),
        Some("error"),
    )?;
    let chat = store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::ReadOnly,
        "chat",
        None,
        None,
    )?;
    assert!(
        store
            .claim_thread_active_run(&thread.id, &chat.id)?
            .is_applied()
    );
    assert!(matches!(
        store.queue_workflow_resume(&run.id, failed.run_epoch),
        Err(legato_db::DbError::Conflict(_))
    ));
    assert_eq!(store.get_run(&run.id)?, failed);
    assert!(
        store
            .clear_thread_active_run_if(&thread.id, &chat.id)?
            .is_applied()
    );
    let (queued, owner) = store.queue_workflow_resume(&run.id, failed.run_epoch)?;
    assert_eq!(
        owner.ok_or("missing owner")?.active_run_id.as_deref(),
        Some(run.id.as_str())
    );
    assert_eq!(queued.status, RunStatus::Queued);
    assert!(queued.finished_at.is_none() && queued.error_code.is_none());
    assert!(
        store
            .queue_workflow_resume(&run.id, failed.run_epoch)
            .is_err()
    );
    assert!(
        store
            .queue_workflow_resume(&run.id, queued.run_epoch)
            .is_err()
    );
    let waiting = store
        .set_queued_run_reason(
            &run.id,
            queued.run_epoch,
            &RunWaitingReason::WaitingConcurrencySlot {
                position: 1,
                limit: 1,
            },
        )?
        .ok_or("position")?;
    assert!(store.start_queued_run(&run.id, queued.run_epoch)?.is_none());
    assert!(
        store
            .clear_thread_active_run_if(&thread.id, &run.id)?
            .is_applied()
    );
    assert!(
        store
            .start_queued_run(&run.id, waiting.run_epoch)?
            .is_none()
    );
    assert!(
        store
            .claim_thread_active_run(&thread.id, &run.id)?
            .is_applied()
    );
    let started = store
        .start_queued_run(&run.id, waiting.run_epoch)?
        .ok_or("start")?;
    assert_eq!(started.status, RunStatus::Running);
    assert!(started.waiting_reason.is_none());
    assert!(
        store
            .start_queued_run(&run.id, waiting.run_epoch)?
            .is_none()
    );
    let gate = store.update_run_status(&run.id, RunStatus::WaitingApproval, None, None, None)?;
    let (reattached, owner) = store.queue_workflow_resume(&run.id, gate.run_epoch)?;
    assert!(owner.is_none());
    assert_eq!(reattached.status, RunStatus::Queued);
    Ok(())
}
