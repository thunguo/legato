use super::{attempt_input, recover_command_failure};
use legato_db::Store;
use legato_protocol::{IsolationMode, NodeKind, NodeStatus, RunShape, RunStatus, WorkspaceMode};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn failed_command() -> TestResult<(
    tempfile::TempDir,
    Store,
    legato_protocol::RunNode,
    legato_protocol::RunNode,
)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("input.db");
    let db = Store::open(&path)?;
    let ws = db.create_workspace(
        "test",
        &dir.path().to_string_lossy(),
        WorkspaceMode::Engineering,
        IsolationMode::ReadOnly,
    )?;
    let thread = db.create_thread(&ws.id, None, "test", WorkspaceMode::Engineering)?;
    let run = db.create_run(
        &thread.id,
        RunShape::Dag,
        IsolationMode::ReadOnly,
        "test",
        None,
        None,
    )?;
    db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let repair = db.create_run_node(
        &run.id,
        "agent",
        NodeKind::Agent,
        "Implement",
        None,
        None,
        &[],
        Some("base"),
    )?;
    let command = db.create_run_node(
        &run.id,
        "check",
        NodeKind::Command,
        "Verify",
        None,
        None,
        std::slice::from_ref(&repair.node_key),
        Some("check"),
    )?;
    db.begin_workflow_attempts_cas(&run.id, None, std::slice::from_ref(&repair))?;
    let repair = db.update_run_node(
        &repair.id,
        NodeStatus::Succeeded,
        None,
        None,
        None,
        None,
        None,
    )?;
    db.begin_workflow_attempts_cas(&run.id, None, std::slice::from_ref(&command))?;
    let command = db.update_run_node(
        &command.id,
        NodeStatus::Failed,
        Some("combined output"),
        Some(1),
        None,
        None,
        Some("AGENT_EXECUTION_FAILED"),
    )?;
    Ok((dir, db, repair, command))
}

#[test]
fn resume_after_command_exit_only_reuses_matching_artifact() -> TestResult {
    let (_dir, db, _repair, command) = failed_command()?;
    let mut artifact = db.create_node_artifact(
        &command.run_id,
        &command.id,
        &command.node_key,
        command.attempt_count,
        legato_protocol::NodeVerdict::Fail,
        "",
        None,
        None,
        &[],
        "out",
        "err",
        Some(1),
        None,
    )?;
    let current = recover_command_failure(command.clone(), Some(artifact.clone()), None)
        .failed_command
        .ok_or("missing failure")?;
    assert_eq!(current.stderr_tail, "err");
    assert_eq!(current.stdout_tail, "out");
    assert_eq!(current.artifact_id.as_ref(), Some(&artifact.id));
    artifact.attempt -= 1;
    let stale = recover_command_failure(command, Some(artifact), None)
        .failed_command
        .ok_or("missing fallback")?;
    assert!(stale.artifact_id.is_none());
    assert!(stale.stderr_tail.is_empty());
    assert_eq!(stale.stdout_tail, "combined output");
    Ok(())
}

#[test]
fn resumed_verification_waits_for_a_transitive_repair_target() -> TestResult {
    let (_dir, db, repair, command) = failed_command()?;
    let policy = legato_protocol::WorkflowRetryPolicy {
        target_node_key: repair.node_key.clone(),
        max_retries: 2,
        inject: vec![],
    };
    let mut completed = std::collections::HashSet::from(["intermediate".to_string()]);
    let [_, mut pending] = db.retry_workflow_nodes_cas(&command, &repair, 2, "failure", None)?;
    pending.deps = vec!["intermediate".to_string()];
    assert!(super::waits_for_repair(&pending, Some(&policy), &completed));
    completed.insert(repair.node_key);
    assert!(!super::waits_for_repair(
        &pending,
        Some(&policy),
        &completed
    ));
    Ok(())
}

#[test]
fn persisted_feedback_is_prompt_only_and_never_changes_shell_input() -> TestResult {
    let (dir, db, repair, command) = failed_command()?;
    let path = dir.path().join("input.db");
    let id = command.run_id.clone();
    db.retry_workflow_nodes_cas(&command, &repair, 2, "real stderr", None)?;
    drop(db);

    let db = Store::open(&path)?;
    let pending = db.list_run_nodes_for_run(&id)?;
    let mut attempts = db.begin_workflow_attempts_cas(&id, None, &pending)?;
    let mut command = attempts.pop().ok_or("missing command")?;
    let repair = attempts.pop().ok_or("missing agent")?;
    assert_eq!(
        attempt_input(&repair, "upstream"),
        "base\n\nupstream\n\nreal stderr"
    );
    assert_eq!(attempt_input(&repair, ""), "base\n\nreal stderr");
    assert_eq!(
        db.get_run_node(&repair.id)?.input_text.as_deref(),
        Some("base")
    );
    command.last_retry_feedback = Some("unexpected feedback".into());
    assert_eq!(attempt_input(&command, "unexpected artifact"), "check");
    Ok(())
}
