use std::path::Path;

use legato_db::Store;
use legato_protocol::{
    DecisionPacket, IsolationMode, PushEvent, RunShape, RunStatus, SessionGoalStatus,
    ThreadGoalSetParams, ThreadLedger, ThreadLedgerGetResult, WorkspaceMode,
};
use serde_json::json;
use tokio::sync::broadcast;

use legato_daemon::test_support::{
    EventPublisher, advance_thread_ledger, append_negative_lesson_to_ledger,
    commit_compare_outcome_to_ledger, commit_decision_packet_to_ledger, format_away_delta_markdown,
    format_ledger_markdown,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn legacy_ledgers_and_goal_params_still_decode() -> TestResult {
    let payload = json!({"thread_id":"tid","goal_md":"build","rev":5,"created_at":123});
    let old: ThreadLedger = serde_json::from_value(payload.clone())?;
    let result: ThreadLedgerGetResult = serde_json::from_value(json!({"ledger":payload}))?;
    assert_eq!(result.ledger.as_ref(), Some(&old));
    assert!(old.acceptance_criteria.is_empty());
    assert_eq!(old.blocked_reason, None);
    let legacy: ThreadGoalSetParams =
        serde_json::from_value(json!({"thread_id":"tid","goal_md":"old"}))?;
    assert!(legacy.acceptance_criteria.is_none());
    Ok(())
}

#[tokio::test]
async fn durable_status_and_handoff_cover_each_turn_shape() -> TestResult {
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "stage4-ledger",
        "virtual-ledger",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let tid = store
        .create_thread(&ws.id, None, "release", WorkspaceMode::Engineering)?
        .id;
    let publisher = EventPublisher::new(store.clone(), broadcast::channel(32).0);
    let mut events = publisher.subscribe_durable();
    let goal = store.upsert_session_goal(&serde_json::from_value(
        json!({"thread_id":tid,"goal_md":"release","acceptance_criteria":["compile", "test"]}),
    )?)?;
    publisher.emit(PushEvent::SessionGoalUpdated(goal.clone()));
    assert!(matches!(
        events.try_recv()?.1,
        PushEvent::SessionGoalUpdated(_)
    ));
    let (seq, PushEvent::ThreadLedgerUpdated(initial)) = events.try_recv()? else {
        return Err("missing criteria".into());
    };
    assert!(seq > 0);
    assert_eq!(initial.acceptance_criteria, ["compile", "test"]);
    let updated = store
        .update_session_goal_progress(
            &goal.id,
            SessionGoalStatus::Blocked,
            1,
            10,
            Some("missing fixture"),
        )?
        .ok_or("missing goal")?;
    // A delayed notification must publish only the newest pending revision once.
    publisher.emit(PushEvent::SessionGoalUpdated(goal));
    publisher.emit(PushEvent::SessionGoalUpdated(updated));
    let replay = store.replay_push_events(seq, 10)?;
    assert_eq!(replay.events.len(), 3);
    let Some(PushEvent::ThreadLedgerUpdated(blocked)) = replay.events.get(1).map(|e| &e.event)
    else {
        return Err("missing blocker".into());
    };
    assert_eq!(blocked.blocked_reason.as_deref(), Some("missing fixture"));
    let md = format_ledger_markdown(blocked);
    assert!(md.contains("compile") && md.contains("missing fixture"));
    assert!(
        format_away_delta_markdown(&store, &tid, initial.rev, blocked)
            .is_some_and(|s| s.contains("missing fixture"))
    );
    let run = store.create_run(
        &tid,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        "release",
        None,
        None,
    )?;
    let running = store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let run_seq = publisher.emit(PushEvent::RunUpdated(running));
    let cleared = store
        .get_latest_thread_ledger(&tid)?
        .ok_or("missing head")?;
    assert!(cleared.blocked_reason.is_none());
    assert!(
        store
            .replay_push_events(run_seq, 10)?
            .events
            .iter()
            .any(|e| matches!(&e.event,PushEvent::ThreadLedgerUpdated(l) if l == &cleared))
    );
    assert!(
        format_away_delta_markdown(&store, &tid, blocked.rev, &cleared)
            .is_some_and(|s| s.contains("Blocker cleared"))
    );
    // An empty path makes fingerprinting return immediately without any Git commands.
    let cwd = Path::new("");
    let single = advance_thread_ledger(
        &store,
        None,
        &tid,
        "single",
        RunShape::Single,
        "release",
        "build passed",
        &[],
        cwd,
    )
    .await
    .ok_or("single")?;
    let dag = advance_thread_ledger(
        &store,
        None,
        &tid,
        "dag",
        RunShape::Dag,
        "release",
        "workflow passed",
        &[],
        cwd,
    )
    .await
    .ok_or("dag")?;
    let discussion =
        commit_decision_packet_to_ledger(&store, &tid, "room", &DecisionPacket::default(), cwd)
            .await
            .ok_or("discussion")?;
    let compare = commit_compare_outcome_to_ledger(&store, &tid, "compare", "adopted", &[], cwd)
        .await
        .ok_or("compare")?;
    let lesson =
        append_negative_lesson_to_ledger(&store, &tid, "rollback", "avoid regressions", cwd)
            .await
            .ok_or("lesson")?;
    for (idx, ledger) in [single, dag, discussion, compare, lesson]
        .into_iter()
        .enumerate()
    {
        assert_eq!(ledger.parent_rev, Some(cleared.rev + idx as i64));
        assert_eq!(ledger.acceptance_criteria, initial.acceptance_criteria);
        assert!(ledger.blocked_reason.is_none());
    }
    let mut replaced = initial.clone();
    replaced.rev += 1;
    replaced.acceptance_criteria.clear();
    assert!(
        format_away_delta_markdown(&store, &tid, initial.rev, &replaced)
            .is_some_and(|d| d.contains("Criteria cleared"))
    );
    Ok(())
}
