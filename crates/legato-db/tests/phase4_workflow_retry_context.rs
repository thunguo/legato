use legato_db::{DbError, Store};
use legato_protocol::{
    IsolationMode, NodeKind, NodeStatus, NodeVerdict, Run, RunNode, RunShape, RunStatus,
    WorkspaceMode,
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;
const FP: Option<&str> = Some("frozen");
const FEEDBACK: &str = "repair `verify`\nreal stderr: missing 文本";

fn workflow(store: &Store) -> TestResult<(Run, RunNode, RunNode)> {
    let ws = store.create_workspace(
        "tests",
        "/workflow-retry",
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let thread = store.create_thread(&ws.id, None, "workflow", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Dag,
        IsolationMode::ReadOnly,
        "test",
        None,
        None,
    )?;
    store.save_workflow_frozen_def(&run.id, "name: test", "frozen")?;
    let run = store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let repair = store.create_run_node(
        &run.id,
        "repair",
        NodeKind::Agent,
        "Repair",
        None,
        None,
        &[],
        Some("base"),
    )?;
    let verify = store.create_run_node(
        &run.id,
        "verify",
        NodeKind::Command,
        "Verify",
        None,
        None,
        std::slice::from_ref(&repair.node_key),
        Some("false"),
    )?;
    Ok((run, repair, verify))
}

fn dispatch(store: &Store, node: &RunNode) -> TestResult<RunNode> {
    let mut rows =
        store.begin_workflow_attempts_cas(&node.run_id, FP, std::slice::from_ref(node))?;
    Ok(rows.pop().ok_or("attempt missing")?)
}

fn complete(store: &Store, node: &RunNode, status: NodeStatus) -> TestResult<RunNode> {
    Ok(store
        .update_run_node_if_epoch(
            &node.id,
            node.attempt_epoch,
            status,
            Some("output"),
            Some(i32::from(status == NodeStatus::Failed)),
            None,
            None,
            None,
        )?
        .into_applied()
        .ok_or("stale completion")?)
}

fn failed_workflow(store: &Store) -> TestResult<(Run, RunNode, RunNode)> {
    let (run, repair, verify) = workflow(store)?;
    let repair = complete(store, &dispatch(store, &repair)?, NodeStatus::Succeeded)?;
    let verify = complete(store, &dispatch(store, &verify)?, NodeStatus::Failed)?;
    Ok((run, repair, verify))
}

#[test]
fn restart_preserves_feedback_epochs_and_spent_budget() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("retry.db");
    let store = Store::open(&path)?;
    let (run, repair, verify) = failed_workflow(&store)?;
    store.increment_workflow_rework(&run.id)?;
    store.set_workflow_borrowed_for_chat(&run.id, false, Some("verify"))?;
    let snapshot = store.get_workflow_frozen_def(&run.id)?;
    let [pending, check] = store.retry_workflow_nodes_cas(&verify, &repair, 1, FEEDBACK, FP)?;
    assert_eq!(pending.attempt_epoch, repair.attempt_epoch + 1);
    assert_eq!(check.attempt_epoch, verify.attempt_epoch + 1);
    assert_eq!(
        (pending.status, check.status),
        (NodeStatus::Pending, NodeStatus::Pending)
    );
    assert_eq!((check.retry_count, check.attempt_count), (1, 1));
    assert_eq!((pending.retry_count, pending.attempt_count), (0, 1));
    assert_eq!(pending.last_retry_feedback.as_deref(), Some(FEEDBACK));
    assert!(check.last_retry_feedback.is_none());
    assert!(complete(&store, &repair, NodeStatus::Failed).is_err());
    assert!(complete(&store, &verify, NodeStatus::Succeeded).is_err());
    assert!(matches!(
        store.retry_workflow_nodes_cas(&verify, &repair, 1, "duplicate", FP),
        Err(DbError::Conflict(_))
    ));
    drop(store);

    let store = Store::open(&path)?;
    assert_eq!(store.get_workflow_frozen_def(&run.id)?, snapshot);
    let expected = vec![pending.clone(), check.clone()];
    assert_eq!(store.list_run_nodes_for_run(&run.id)?, expected);
    assert_eq!(store.list_run_nodes_for_thread(&run.thread_id)?, expected);
    let repair = store.reset_run_node_for_resume(&pending.id, Some("manual override"))?;
    let repair = dispatch(&store, &repair)?;
    assert_eq!(repair.input_text.as_deref(), Some("manual override"));
    assert_eq!(repair.last_retry_feedback.as_deref(), Some(FEEDBACK));
    assert_eq!(repair.attempt_count, 2);
    let repair = complete(&store, &repair, NodeStatus::Succeeded)?;
    let check = store.reset_run_node_for_resume(&check.id, None)?;
    let check = dispatch(&store, &check)?;
    assert_eq!((check.retry_count, check.attempt_count), (1, 2));
    let check = complete(&store, &check, NodeStatus::Failed)?;
    assert!(matches!(
        store.retry_workflow_nodes_cas(&check, &repair, 1, "extra", FP),
        Err(DbError::Conflict(_))
    ));
    assert_eq!(store.get_run_node(&repair.id)?, repair);
    assert_eq!(store.get_run_node(&check.id)?, check);
    Ok(())
}

#[test]
fn interruption_mid_repair_keeps_feedback_and_never_refunds_retries() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("interrupted.db");
    let store = Store::open(&path)?;
    let (run, repair, verify) = failed_workflow(&store)?;
    let [pending, check] = store.retry_workflow_nodes_cas(&verify, &repair, 2, FEEDBACK, FP)?;
    let abandoned = dispatch(&store, &pending)?;
    drop(store);

    let store = Store::open(&path)?;
    let interrupted = store
        .reconcile_interrupted_runs()?
        .pop()
        .ok_or("missing interrupted run")?;
    assert!(
        store.save_resume_checkpoint(&legato_protocol::RunResumeCheckpoint {
            run_id: run.id.clone(),
            run_epoch: interrupted.run_epoch,
            worktree_path: None,
            partial_diff_blob_hash: None,
            native_session_id: None,
            interrupted_node_keys: vec![pending.node_key, check.node_key.clone()],
            nodes: vec![],
        })?
    );
    store.claim_interrupted_run(&run.id, interrupted.run_epoch, FP)?;
    store.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    assert!(complete(&store, &abandoned, NodeStatus::Succeeded).is_err());
    assert!(dispatch(&store, &check).is_err());
    let repair = dispatch(&store, &store.get_run_node(&repair.id)?)?;
    assert_eq!(repair.attempt_count, 3);
    assert_eq!(repair.last_retry_feedback.as_deref(), Some(FEEDBACK));
    let repair = complete(&store, &repair, NodeStatus::Succeeded)?;
    let verify = dispatch(&store, &store.get_run_node(&verify.id)?)?;
    assert_eq!((verify.retry_count, verify.attempt_count), (1, 2));
    let verify = complete(&store, &verify, NodeStatus::Failed)?;
    let [next, charged] =
        store.retry_workflow_nodes_cas(&verify, &repair, 2, "second failure", FP)?;
    assert_eq!(next.last_retry_feedback.as_deref(), Some("second failure"));
    assert_eq!(charged.retry_count, 2);
    Ok(())
}

#[test]
fn stale_target_rolls_back_both_resets_and_budget() -> TestResult {
    let store = Store::open_in_memory()?;
    let (run, repair, verify) = failed_workflow(&store)?;
    let advanced = store.advance_node_attempt_epoch(&repair.id)?;
    assert!(matches!(
        store.retry_workflow_nodes_cas(&verify, &repair, 2, FEEDBACK, FP),
        Err(DbError::Conflict(_))
    ));
    assert_eq!(
        store.list_run_nodes_for_run(&run.id)?,
        [advanced.clone(), verify.clone()]
    );
    let [repair, check] = store.retry_workflow_nodes_cas(&verify, &advanced, 2, FEEDBACK, FP)?;
    let mut stale = check.clone();
    stale.attempt_epoch -= 1;
    assert!(matches!(
        store.begin_workflow_attempts_cas(&run.id, FP, &[repair.clone(), stale]),
        Err(DbError::Conflict(_))
    ));
    assert_eq!(store.get_run_node(&repair.id)?, repair);
    assert_eq!(dispatch(&store, &repair)?.attempt_count, 2);
    assert!(dispatch(&store, &repair).is_err());
    Ok(())
}

#[test]
fn parallel_checks_charge_independently_and_reopen_one_repair() -> TestResult {
    let store = Store::open_in_memory()?;
    let (run, repair, verify) = failed_workflow(&store)?;
    let second = store.create_run_node(
        &run.id,
        "lint",
        NodeKind::Command,
        "Lint",
        None,
        None,
        std::slice::from_ref(&repair.node_key),
        Some("lint"),
    )?;
    let second = complete(&store, &dispatch(&store, &second)?, NodeStatus::Failed)?;
    let [pending, check] = store.retry_workflow_nodes_cas(&verify, &repair, 1, FEEDBACK, FP)?;
    assert!(matches!(
        store.retry_workflow_nodes_cas(&second, &repair, 1, "stale", FP),
        Err(DbError::Conflict(_))
    ));
    assert_eq!(store.get_run_node(&second.id)?, second);
    let [latest, lint] =
        store.retry_workflow_nodes_cas(&second, &pending, 1, "lint failure", FP)?;
    assert_eq!((check.retry_count, lint.retry_count), (1, 1));
    assert_eq!(store.get_run_node(&verify.id)?, check);
    assert!(dispatch(&store, &pending).is_err());
    let claimed = dispatch(&store, &latest)?;
    assert_eq!(claimed.attempt_count, 2);
    assert_eq!(claimed.last_retry_feedback.as_deref(), Some("lint failure"));
    Ok(())
}

#[test]
fn frozen_state_and_run_status_fence_retry() -> TestResult {
    let store = Store::open_in_memory()?;
    let (run, repair, verify) = failed_workflow(&store)?;
    let retry = |fp| store.retry_workflow_nodes_cas(&verify, &repair, 2, FEEDBACK, fp);
    assert!(matches!(
        retry(Some("different")),
        Err(DbError::Conflict(_))
    ));
    store.set_workflow_borrowed_for_chat(&run.id, true, Some("verify"))?;
    assert!(matches!(retry(FP), Err(DbError::Conflict(_))));
    store.set_workflow_borrowed_for_chat(&run.id, false, None)?;
    store.update_run_status(&run.id, RunStatus::Cancelled, None, None, None)?;
    assert!(matches!(retry(FP), Err(DbError::Conflict(_))));
    assert_eq!(store.list_run_nodes_for_run(&run.id)?, [repair, verify]);
    Ok(())
}

#[test]
fn legacy_upgrade_recovers_attempts_and_already_reset_failures_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.db");
    let store = Store::open(&path)?;
    let (run, repair, verify) = failed_workflow(&store)?;
    for (node, number, verdict) in [
        (&repair, 3, NodeVerdict::Pass),
        (&verify, 1, NodeVerdict::Fail),
        (&verify, 2, NodeVerdict::Fail),
    ] {
        store.create_node_artifact(
            &run.id,
            &node.id,
            &node.node_key,
            number,
            verdict,
            "",
            None,
            None,
            &[],
            "",
            "",
            None,
            None,
        )?;
    }
    for _ in 0..2 {
        store.reset_run_node_for_resume(&verify.id, None)?;
    }
    drop(store);
    rusqlite::Connection::open(&path)?.execute_batch(
        "ALTER TABLE run_nodes DROP COLUMN retry_count;
         ALTER TABLE run_nodes DROP COLUMN attempt_count;
         ALTER TABLE run_nodes DROP COLUMN last_retry_feedback;",
    )?;
    let store = Store::open(&path)?;
    let check = store.get_run_node(&verify.id)?;
    assert_eq!((check.retry_count, check.attempt_count), (2, 2));
    let target = store.get_run_node(&repair.id)?;
    assert_eq!((target.retry_count, target.attempt_count), (0, 3));
    let check = dispatch(&store, &check)?;
    drop(store);
    let store = Store::open(&path)?;
    assert_eq!(store.get_run_node(&verify.id)?, check);
    assert_eq!(check.attempt_count, 3);
    Ok(())
}

#[test]
fn old_run_node_payloads_default_to_unused_context() -> TestResult {
    let store = Store::open_in_memory()?;
    let (_, node, _) = workflow(&store)?;
    let mut old = serde_json::to_value(&node)?;
    let fields = old.as_object_mut().ok_or("object required")?;
    for field in ["attempt_count", "retry_count", "last_retry_feedback"] {
        fields.remove(field);
    }
    assert_eq!(serde_json::from_value::<RunNode>(old)?, node);
    Ok(())
}
