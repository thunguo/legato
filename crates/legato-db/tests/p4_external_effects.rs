use legato_db::{DbError, DbResult, EffectScope, ExternalOperation as Op, NewMcpAuditLog, Store};
use legato_protocol::{
    ExternalSideEffectStatus as Status, IsolationMode, McpApprovalPolicy, NodeKind, RunNode,
    RunShape, WorkspaceMode,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn turn(store: &Store, thread: &str) -> DbResult<RunNode> {
    let run = store.create_run(
        thread,
        RunShape::Dag,
        IsolationMode::WorktreeCow,
        "publish",
        None,
        None,
    )?;
    store.create_run_node(
        &run.id,
        "publish",
        NodeKind::Agent,
        "Publish",
        None,
        None,
        &[],
        None,
    )
}

fn scope(node: &RunNode) -> EffectScope<'_> {
    EffectScope::Node {
        run_id: &node.run_id,
        node_id: &node.id,
        attempt_epoch: node.attempt_epoch,
    }
}

#[test]
fn durable_reservations_fence_stale_writes_and_preserve_uncertainty() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("effects.sqlite");
    let db = Store::open(&path)?;
    let ws = db.create_workspace(
        "ws",
        "/missing",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = db.create_thread(&ws.id, None, "thread", ws.mode)?;
    let node = turn(&db, &thread.id)?;
    let key = db.begin_external_side_effect(
        scope(&node),
        Op::McpWrite("forge__comment\n`"),
        Some("private-request"),
    )?;
    assert_eq!(key, format!("{}:{}:e1:mcp.write:1", node.run_id, node.id));
    assert_eq!(db.external_side_effect(&key)?.status, Status::Pending);
    assert!(db.completed_side_effect_summary(&node.run_id)?.is_empty());
    drop(db);
    let db = Store::open(&path)?;
    assert!(matches!(
        db.begin_external_side_effect(scope(&node), Op::GitPush, Some("private-request")),
        Err(DbError::Conflict(_))
    ));
    let other = db.begin_external_side_effect(scope(&node), Op::GitPush, None)?;
    assert!(other.ends_with(":e1:git.push:2"));
    let newer = db.advance_node_attempt_epoch(&node.id)?;
    assert!(matches!(
        db.begin_external_side_effect(scope(&node), Op::GitPush, None),
        Err(DbError::Conflict(_))
    ));
    let third =
        db.begin_external_side_effect(scope(&newer), Op::ForgeWrite, Some("private-request"))?;
    assert!(third.ends_with(":e2:forge.write:1"));
    db.finish_external_side_effect(&key, Status::Completed)?;
    assert!(
        db.finish_external_side_effect(&key, Status::Failed)
            .is_err()
    );
    db.finish_external_side_effect(&other, Status::Unknown)?;
    let summary = db.completed_side_effect_summary(&node.run_id)?;
    assert!(summary.contains("MCP forge__comment__") && summary.contains(&key));
    assert!(
        !summary.contains("private-request")
            && !summary.contains(&other)
            && !summary.contains(&third)
    );
    let effects = db.rollback_side_effects(&thread.id, &node.run_id)?;
    assert_eq!(
        effects.iter().map(|e| e.status).collect::<Vec<_>>(),
        [Status::Completed, Status::Unknown, Status::Pending]
    );
    Ok(())
}

#[test]
fn rollback_excludes_unrelated_turns_read_only_forge_calls_and_failures() -> TestResult {
    let db = Store::open_in_memory()?;
    let ws = db.create_workspace(
        "ws",
        "/missing",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = db.create_thread(&ws.id, None, "thread", ws.mode)?;
    let other = db.create_thread(&ws.id, None, "other", ws.mode)?;
    let before = turn(&db, &thread.id)?;
    let target = turn(&db, &thread.id)?;
    let after = turn(&db, &thread.id)?;
    let unrelated = turn(&db, &other.id)?;
    for (where_, op, status) in [
        (scope(&before), Op::GitPush, Status::Completed),
        (scope(&target), Op::ForgeRead, Status::Completed),
        (scope(&target), Op::McpWrite("failed"), Status::Failed),
        (scope(&target), Op::ForgeWrite, Status::Completed),
        (scope(&after), Op::McpWrite("chat__send"), Status::Completed),
        (scope(&unrelated), Op::GitPush, Status::Completed),
        (
            EffectScope::Workspace(&ws.id),
            Op::GitPush,
            Status::Completed,
        ),
        (
            EffectScope::Workspace("other"),
            Op::GitPush,
            Status::Completed,
        ),
        (
            EffectScope::Standalone,
            Op::McpWrite("chat__send"),
            Status::Completed,
        ),
    ] {
        let key = db.begin_external_side_effect(where_, op, None)?;
        db.finish_external_side_effect(&key, status)?;
    }
    let effects = db.rollback_side_effects(&thread.id, &target.run_id)?;
    assert_eq!(
        effects.iter().map(|e| e.op.as_str()).collect::<Vec<_>>(),
        ["forge.write", "mcp.write", "git.push"]
    );
    assert!(effects[2].run_id.is_none());
    assert!(db.rollback_side_effects(&other.id, &target.run_id).is_err());
    let summary = db.completed_side_effect_summary(&target.run_id)?;
    assert_eq!(summary.lines().count(), 2);
    assert!(summary.contains("forge.write") && !summary.contains("forge.read"));
    Ok(())
}

#[test]
fn competing_writers_share_one_sequence_and_reject_duplicate_dispatch() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("effects.sqlite");
    let stores = [Store::open(&path)?, Store::open(&path)?];
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let workers = stores.map(|db| {
        let start = barrier.clone();
        std::thread::spawn(move || {
            start.wait();
            let scope = EffectScope::Workspace("w");
            let first = db.begin_external_side_effect(scope, Op::GitPush, Some("duplicate"));
            let next = db.begin_external_side_effect(scope, Op::ForgeWrite, None);
            (first, next)
        })
    });
    let mut keys = Vec::new();
    let mut conflicts = 0;
    for worker in workers {
        let (first, next) = worker.join().map_err(|_| "writer panic")?;
        match first {
            Ok(key) => keys.push(key),
            Err(DbError::Conflict(_)) => conflicts += 1,
            Err(error) => return Err(error.into()),
        }
        keys.push(next?);
    }
    assert_eq!(conflicts, 1);
    let mut seq: Vec<_> = keys
        .iter()
        .filter_map(|key| key.rsplit(':').next())
        .collect();
    seq.sort();
    assert_eq!(seq, ["1", "2", "3"]);
    Ok(())
}

#[test]
fn mcp_audit_key_survives_upgrade_and_reopen() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("effects.sqlite");
    drop(Store::open(&path)?);
    rusqlite::Connection::open(&path)?.execute_batch(
        "DROP TABLE external_side_effects; ALTER TABLE mcp_audit_logs DROP COLUMN idempotency_key;",
    )?;
    let db = Store::open(&path)?;
    let key =
        db.begin_external_side_effect(EffectScope::Standalone, Op::McpWrite("chat__send"), None)?;
    db.insert_mcp_audit_log(NewMcpAuditLog {
        server_id: "chat",
        server_name: "Chat",
        tool_name: "send",
        namespaced_name: "chat__send",
        workspace_id: None,
        thread_id: None,
        run_id: None,
        node_id: None,
        agent_id: None,
        approval_policy: McpApprovalPolicy::Auto,
        approval_outcome: "auto_allowed",
        attention_item_id: None,
        arguments_json: "{}",
        idempotency_key: Some(&key),
        is_error: false,
        error_message: None,
        duration_ms: 3,
    })?;
    drop(db);
    let db = Store::open(&path)?;
    let logs = db.list_mcp_audit_logs(None, None, None, 10)?;
    assert_eq!(logs[0].idempotency_key.as_deref(), Some(key.as_str()));
    Ok(())
}
