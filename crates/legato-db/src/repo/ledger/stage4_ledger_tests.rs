use legato_protocol::{
    IsolationMode, RunResumeCheckpoint, RunShape, RunStatus, RunWaitingReason, SessionGoalStatus,
    ThreadGoalSetParams, ThreadLedger, WorkspaceMode,
};
use serde_json::json;

use crate::{CasOutcome, DbResult, Store};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn thread(store: &Store) -> DbResult<String> {
    let ws = store.create_workspace(
        "ledger",
        "virtual-ledger",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    Ok(store
        .create_thread(&ws.id, None, "ledger", WorkspaceMode::Engineering)?
        .id)
}

#[test]
fn legacy_schema_upgrades_twice_and_round_trips_history() -> TestResult {
    let store = Store::open_in_memory()?;
    let tid = thread(&store)?;
    store.with_write(|conn| {
        conn.execute_batch("ALTER TABLE thread_ledgers DROP COLUMN acceptance_criteria_json;
            ALTER TABLE thread_ledgers DROP COLUMN blocked_reason;")?;
        conn.execute("INSERT INTO thread_ledgers (thread_id,rev,goal_md,created_at) VALUES (?1,1,'legacy',1)", [&tid])?;
        crate::migrations::initialize_schema(conn)?;
        crate::migrations::initialize_schema(conn)
    })?;
    let mut ledger = store
        .get_latest_thread_ledger(&tid)?
        .ok_or("legacy missing")?;
    assert_eq!(ledger.goal_md, "legacy");
    assert!(ledger.acceptance_criteria.is_empty());
    assert_eq!(ledger.blocked_reason, None);
    ledger.rev = 0;
    ledger.parent_rev = Some(1);
    ledger.acceptance_criteria = vec!["通过验收".into(), "no \"warnings\"".into()];
    ledger.blocked_reason = Some("Waiting for owner".into());
    let saved = store.insert_thread_ledger(&ledger)?;
    assert_eq!(store.list_thread_ledgers(&tid)?.last(), Some(&saved));
    assert_eq!(store.get_thread_ledger_at_rev(&tid, 2)?, Some(saved));
    assert_eq!(store.truncate_thread_ledgers_after_rev(&tid, 1)?, 1);
    assert_eq!(
        store
            .get_latest_thread_ledger(&tid)?
            .ok_or("rollback missing")?
            .blocked_reason,
        None
    );
    Ok(())
}

#[test]
fn goal_updates_are_transactional_replaceable_and_stale_safe() -> TestResult {
    let store = Store::open_in_memory()?;
    let tid = thread(&store)?;
    let mut params: ThreadGoalSetParams =
        serde_json::from_value(json!({"thread_id":tid,"goal_md":" Fix build "}))?;
    let goal = store.upsert_session_goal(&params)?;
    let head = || {
        store
            .get_latest_thread_ledger(&tid)?
            .ok_or(crate::DbError::NotFound("ledger".into()))
    };
    assert_eq!(head()?.acceptance_criteria, ["Fix build"]);
    store.update_session_goal_progress(
        &goal.id,
        SessionGoalStatus::Blocked,
        1,
        12,
        Some(" token cap "),
    )?;
    let blocked = head()?;
    assert_eq!(blocked.blocked_reason.as_deref(), Some("token cap"));
    store.update_session_goal_progress(
        &goal.id,
        SessionGoalStatus::Active,
        1,
        12,
        Some("continue"),
    )?;
    assert_eq!(head()?.blocked_reason, None);
    let active = head()?;
    store.update_session_goal_progress(&goal.id, SessionGoalStatus::Active, 2, 20, None)?;
    assert_eq!(head()?, active);
    params.acceptance_criteria = Some(vec![
        " compile ".into(),
        "".into(),
        "compile".into(),
        "test".into(),
    ]);
    let next = store.upsert_session_goal(&params)?;
    assert!(
        store
            .update_session_goal_progress(
                &goal.id,
                SessionGoalStatus::Blocked,
                2,
                20,
                Some("stale")
            )?
            .is_none()
    );
    assert_eq!(store.get_session_goal(&tid)?, Some(next.clone()));
    assert_eq!(head()?.acceptance_criteria, ["compile", "test"]);
    store.update_session_goal_progress(
        &next.id,
        SessionGoalStatus::Blocked,
        1,
        7,
        Some("need approval"),
    )?;
    assert!(store.stop_session_goal(&tid)?);
    assert_eq!(head()?.blocked_reason, None);
    assert_eq!(
        store.get_thread_ledger_at_rev(&tid, blocked.rev)?,
        Some(blocked)
    );
    params.acceptance_criteria = Some(vec![]);
    let last = store.upsert_session_goal(&params)?;
    let rebased = store.commit_thread_turn(ThreadLedger {
        rev: 0,
        parent_rev: Some(active.rev),
        ..active
    })?;
    assert!(rebased.acceptance_criteria.is_empty());
    store.update_session_goal_progress(
        &last.id,
        SessionGoalStatus::Paused,
        1,
        15,
        Some("paused"),
    )?;
    assert_eq!(head()?.blocked_reason.as_deref(), Some("paused"));
    store.update_session_goal_progress(&last.id, SessionGoalStatus::Done, 1, 15, Some("done"))?;
    assert!(head()?.blocked_reason.is_none());
    store.with_write(|conn| {
        conn.execute_batch("CREATE TRIGGER reject_revision BEFORE INSERT ON thread_ledgers BEGIN SELECT RAISE(ABORT, 'stop'); END;")?;
        Ok(())
    })?;
    assert!(store.upsert_session_goal(&params).is_err());
    assert_eq!(
        store.get_session_goal(&tid)?.ok_or("missing goal")?.id,
        last.id
    );
    Ok(())
}

#[test]
fn queue_approval_failure_and_recovery_follow_the_owner() -> TestResult {
    let store = Store::open_in_memory()?;
    let tid = thread(&store)?;
    let create = || {
        store.create_run(
            &tid,
            RunShape::Single,
            IsolationMode::WorktreeCow,
            "build",
            None,
            None,
        )
    };
    let run = create()?;
    store.claim_thread_active_run(&tid, &run.id)?;
    let reason = || {
        store
            .get_latest_thread_ledger(&tid)
            .map(|l| l.and_then(|l| l.blocked_reason))
    };
    let wait = RunWaitingReason::WaitingConcurrencySlot {
        position: 3,
        limit: 2,
    };
    let queue = store
        .set_queued_run_reason(&run.id, run.run_epoch, &wait)?
        .ok_or("wait missing")?;
    assert!(reason()?.is_some_and(|s| s.contains("position 3, limit 2")));
    let cooldown = RunWaitingReason::WaitingCooldown {
        slot_key: "private".into(),
        reset_at_ms: 1_800_000_000_000,
    };
    store.set_queued_run_reason(&run.id, queue.run_epoch, &cooldown)?;
    assert!(reason()?.is_some_and(|s| s.contains("cooldown") && !s.contains("private")));
    assert!(
        store
            .set_queued_run_reason(&run.id, run.run_epoch, &wait)?
            .is_none()
    );
    assert!(matches!(
        store.transition_run_status_cas(
            &run.id,
            &[RunStatus::Queued],
            RunStatus::Running,
            None,
            None,
            None
        )?,
        CasOutcome::Applied(_)
    ));
    assert_eq!(reason()?, None);
    store.update_run_status(&run.id, RunStatus::WaitingApproval, None, None, None)?;
    assert!(reason()?.is_some_and(|s| s.contains("approval")));
    let other = create()?;
    store.update_run_status(&other.id, RunStatus::Cancelled, None, None, None)?;
    assert!(reason()?.is_some_and(|s| s.contains("approval")));
    store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    assert_eq!(reason()?, None);
    let interrupted = store
        .reconcile_interrupted_runs()?
        .pop()
        .ok_or("no interruption")?;
    assert!(reason()?.is_some_and(|s| s.contains("resume")));
    let cp = RunResumeCheckpoint {
        run_id: run.id.clone(),
        run_epoch: interrupted.run_epoch,
        worktree_path: None,
        partial_diff_blob_hash: None,
        native_session_id: None,
        interrupted_node_keys: vec![],
        nodes: vec![],
    };
    assert!(store.save_resume_checkpoint(&cp)?);
    store.claim_interrupted_run(&run.id, cp.run_epoch, None)?;
    assert_eq!(reason()?, None);
    store.transition_run_status_cas(
        &run.id,
        &[RunStatus::Queued],
        RunStatus::Failed,
        None,
        Some("CHECK_FAILED"),
        Some("secret details"),
    )?;
    assert!(reason()?.is_some_and(|s| s.contains("CHECK_FAILED") && !s.contains("secret")));
    assert!(matches!(
        store.transition_run_status_cas(
            &run.id,
            &[RunStatus::Queued],
            RunStatus::Succeeded,
            None,
            None,
            None
        )?,
        CasOutcome::Stale { .. }
    ));
    assert!(reason()?.is_some());
    Ok(())
}

#[test]
fn pending_wait_survives_patrol_goal_replacement_and_memory_edits() -> TestResult {
    let store = Store::open_in_memory()?;
    let tid = thread(&store)?;
    let params: ThreadGoalSetParams =
        serde_json::from_value(json!({"thread_id":tid,"goal_md":"ship"}))?;
    let goal = store.upsert_session_goal(&params)?;
    let run = store.create_run(
        &tid,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        "ship",
        None,
        None,
    )?;
    let waiting = store
        .set_queued_run_reason(
            &run.id,
            run.run_epoch,
            &RunWaitingReason::WaitingConcurrencySlot {
                position: 1,
                limit: 2,
            },
        )?
        .ok_or("missing queue entry")?;
    let head = || {
        store
            .get_latest_thread_ledger(&tid)?
            .ok_or(crate::DbError::NotFound("ledger".into()))
    };
    let queued = head()?;
    assert!(queued.blocked_reason.is_some());
    store.update_session_goal_progress(&goal.id, SessionGoalStatus::Active, 1, 1, None)?;
    assert_eq!(head()?, queued);
    store.upsert_session_goal(&params)?;
    assert_eq!(head()?.blocked_reason, queued.blocked_reason);
    let turn = ThreadLedger {
        thread_id: tid.clone(),
        parent_rev: Some(queued.rev),
        source_run_id: Some("lesson".into()),
        ..ThreadLedger::default()
    };
    let lesson = store.commit_thread_turn(turn.clone())?;
    assert_eq!(lesson.blocked_reason, queued.blocked_reason);
    assert_eq!(lesson.acceptance_criteria, ["ship"]);
    let mut enriched = lesson.clone();
    enriched.open_questions.push("test?".into());
    assert_eq!(store.enrich_thread_turn(&lesson, &enriched)?, enriched);
    assert!(matches!(
        store.commit_thread_turn(turn),
        Err(crate::DbError::Conflict(_))
    ));
    let event = legato_protocol::PushEvent::RunUpdated(waiting.clone());
    // A newer committed turn has already inherited this state and will be published independently.
    assert!(
        store
            .persist_status_with_ledger(Some(&run.id), &tid, &event)?
            .1
            .is_none()
    );
    store.claim_thread_active_run(&tid, &run.id)?;
    let running = store
        .start_queued_run(&run.id, waiting.run_epoch)?
        .ok_or("not admitted")?;
    assert!(head()?.blocked_reason.is_none());
    assert!(store.enrich_thread_turn(&enriched, &lesson).is_err());
    let event = legato_protocol::PushEvent::RunUpdated(running);
    let (seq, push) = store.persist_status_with_ledger(Some(&run.id), &tid, &event)?;
    assert_eq!(
        push,
        Some((
            seq + 1,
            legato_protocol::PushEvent::ThreadLedgerUpdated(head()?)
        ))
    );
    assert!(
        store
            .persist_status_with_ledger(Some(&run.id), &tid, &event)?
            .1
            .is_none()
    );
    Ok(())
}

#[test]
fn pending_status_and_criteria_survive_reopening_and_replay_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("stage4-ledger.db");
    let (tid, event, expected) = {
        let store = Store::open(&path)?;
        let tid = thread(&store)?;
        let params = serde_json::from_value(
            json!({"thread_id":tid,"goal_md":"release","acceptance_criteria":["lint","test"]}),
        )?;
        let goal = store.upsert_session_goal(&params)?;
        let updated = store
            .update_session_goal_progress(
                &goal.id,
                SessionGoalStatus::Blocked,
                3,
                15,
                Some("missing tool"),
            )?
            .ok_or("goal missing")?;
        let head = store
            .get_latest_thread_ledger(&tid)?
            .ok_or("missing head")?;
        (
            tid,
            legato_protocol::PushEvent::SessionGoalUpdated(updated),
            head,
        )
    };
    let store = Store::open(&path)?;
    assert_eq!(expected.acceptance_criteria, ["lint", "test"]);
    assert_eq!(expected.blocked_reason.as_deref(), Some("missing tool"));
    assert_eq!(
        store.get_latest_thread_ledger(&tid)?.as_ref(),
        Some(&expected)
    );
    let (seq, update) = store.persist_status_with_ledger(None, &tid, &event)?;
    assert_eq!(
        update,
        Some((
            seq + 1,
            legato_protocol::PushEvent::ThreadLedgerUpdated(expected)
        ))
    );
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(store.replay_push_events(seq, 10)?.events.len(), 1);
    assert!(
        store
            .persist_status_with_ledger(None, &tid, &event)?
            .1
            .is_none()
    );
    Ok(())
}
