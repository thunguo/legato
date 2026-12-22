use legato_protocol::{
    IsolationMode, McpApprovalPolicy, NodeKind, NodeStatus, RunShape, RunStatus, WorkspaceMode,
};

use crate::codec::sha256_hex;
use crate::{DbError, DbResult, NewCodeExecution, NewMcpAuditLog, Store};

struct Scope {
    workspace: String,
    thread: String,
    run: String,
    node: String,
}

impl Scope {
    fn create(db: &Store, path: &str) -> DbResult<Self> {
        let mode = WorkspaceMode::Engineering;
        let isolation = IsolationMode::WorktreeCow;
        let ws = db.create_workspace("test", path, mode, isolation)?;
        let thread = db.create_thread(&ws.id, None, "test", mode)?;
        let run = db.create_run(&thread.id, RunShape::Dag, isolation, "test", None, None)?;
        let node =
            db.create_run_node(&run.id, "a", NodeKind::Agent, "test", None, None, &[], None)?;
        db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
        db.update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)?;
        Ok(Self {
            workspace: ws.id,
            thread: thread.id,
            run: run.id,
            node: node.id,
        })
    }

    fn entry<'a>(&'a self, id: &'a str) -> NewCodeExecution<'a> {
        NewCodeExecution {
            id,
            request_hash: id,
            workspace_id: &self.workspace,
            thread_id: &self.thread,
            run_id: &self.run,
            node_id: &self.node,
            attempt_epoch: 1,
            script_hash: "script",
        }
    }

    fn audit_entry(&self) -> NewMcpAuditLog<'_> {
        NewMcpAuditLog {
            server_id: "mock",
            server_name: "mock",
            tool_name: "read",
            namespaced_name: "mock__read",
            workspace_id: Some(&self.workspace),
            thread_id: Some(&self.thread),
            run_id: Some(&self.run),
            node_id: Some(&self.node),
            agent_id: None,
            approval_policy: McpApprovalPolicy::Auto,
            approval_outcome: "auto_allowed",
            attention_item_id: None,
            arguments_json: "{}",
            idempotency_key: None,
            is_error: false,
            error_message: None,
            duration_ms: 1,
        }
    }

    fn audit(&self, db: &Store) -> DbResult<String> {
        Ok(db.insert_mcp_audit_log(self.audit_entry())?.id)
    }
}

#[test]
fn rejected_call_link_rolls_back_the_audit() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let scope = Scope::create(&db, "/one")?;
    db.begin_code_execution(&scope.entry("one"))?;
    let record = || db.insert_code_call_audit(scope.audit_entry(), "one", 1, "args", "schema");
    let first = record()?;
    assert!(record().is_err());
    let logs = db.list_mcp_audit_logs(None, None, Some(&scope.run), 10)?;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].id, first.id);
    Ok(())
}

#[test]
fn single_terminal_outcome_and_scoped_child_audits() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let scope = Scope::create(&db, "/one")?;
    let other = Scope::create(&db, "/two")?;
    let entry = scope.entry("first");
    for bad in [
        NewCodeExecution {
            workspace_id: &other.workspace,
            ..entry
        },
        NewCodeExecution {
            thread_id: &other.thread,
            ..entry
        },
        NewCodeExecution {
            run_id: &other.run,
            ..entry
        },
        NewCodeExecution {
            node_id: &other.node,
            ..entry
        },
        NewCodeExecution {
            attempt_epoch: 2,
            ..entry
        },
    ] {
        assert!(matches!(
            db.begin_code_execution(&bad),
            Err(DbError::Conflict(_))
        ));
    }
    db.begin_code_execution(&entry)?;
    db.begin_code_execution(&scope.entry("second"))?;
    let call = scope.audit(&db)?;
    let another = scope.audit(&db)?;
    let foreign = other.audit(&db)?;
    let link = |id, ordinal, audit: &str| db.link_code_call(id, ordinal, audit, "args", "schema");
    assert!(link("first", 1, &foreign).is_err());
    assert!(link("first", 1, "unknown").is_err());
    link("first", 1, &call)?;
    assert!(link("second", 1, &call).is_err());
    assert!(link("first", 1, &another).is_err());
    assert!(
        db.finish_code_execution("first", "running", 0, 0, false)
            .is_err()
    );
    assert!(
        db.finish_code_execution("first", "ok", 0, u64::MAX, false)
            .is_err()
    );
    db.finish_code_execution("first", "completed", 1, 42, true)?;
    assert!(
        db.finish_code_execution("first", "failed", 0, 0, false)
            .is_err()
    );
    assert!(link("first", 2, &another).is_err());
    link("second", 1, &another)?;
    db.reconcile_interrupted_runs()?;
    db.with_read(|conn| {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM code_executions e JOIN code_calls c ON e.id=c.execution_id
             WHERE e.finished_at IS NOT NULL AND e.calls=1 AND c.ordinal=1 AND c.args_hash='args'
               AND c.schema_hash='schema' AND ((e.id='first' AND e.status='completed' AND e.bytes=42
               AND e.truncated=1 AND c.audit_id=?1) OR (e.id='second' AND e.status='interrupted'))",
            [call],
            |row| row.get(0),
        )?;
        assert_eq!(count, 2);
        Ok(())
    })
}

#[test]
fn opaque_artifacts_require_the_original_execution_and_current_attempt() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let scope = Scope::create(&db, "/one")?;
    db.begin_code_execution(&scope.entry("one"))?;
    db.begin_code_execution(&scope.entry("two"))?;
    let content = b"\x00\xffprivate";
    let id = db.put_code_artifact("one", content)?;
    let second = db.put_code_artifact("two", content)?;
    assert_ne!(id, second);
    assert!(!id.contains(&sha256_hex(content)));
    assert!(db.get_blob(&sha256_hex(content)).is_err());
    assert!(matches!(
        db.get_code_artifact("two", &id),
        Err(DbError::NotFound(_))
    ));
    assert!(db.get_code_artifact("one", &sha256_hex(content)).is_err());
    db.finish_code_execution("one", "ok", 0, 9, false)?;
    assert_eq!(db.get_code_artifact("one", &id)?, content);
    assert!(db.put_code_artifact("one", content).is_err());
    db.advance_node_attempt_epoch(&scope.node)?;
    assert!(db.get_code_artifact("one", &id).is_err());
    assert!(db.get_code_artifact("two", &second).is_err());
    assert!(db.put_code_artifact("two", content).is_err());
    assert!(db.begin_code_execution(&scope.entry("stale")).is_err());
    db.finish_code_execution("two", "cancelled", 0, 0, false)?;
    db.update_run_status(&scope.run, RunStatus::Cancelled, None, None, None)?;
    assert!(
        db.begin_code_execution(&NewCodeExecution {
            attempt_epoch: 2,
            ..scope.entry("late")
        })
        .is_err()
    );
    Ok(())
}

#[test]
fn only_active_attempts_can_start_and_cancellation_revokes_reads() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let scope = Scope::create(&db, "/scope")?;
    let entry = scope.entry("one");
    db.update_run_node(
        &scope.node,
        NodeStatus::Pending,
        None,
        None,
        None,
        None,
        None,
    )?;
    assert!(db.begin_code_execution(&entry).is_err());
    db.update_run_node(
        &scope.node,
        NodeStatus::WaitingApproval,
        None,
        None,
        None,
        None,
        None,
    )?;
    db.begin_code_execution(&entry)?;
    let id = db.put_code_artifact(entry.id, b"result")?;
    db.finish_code_execution(entry.id, "cancelled", 0, 6, false)?;
    assert!(db.get_code_artifact(entry.id, &id).is_err());
    Ok(())
}

#[test]
fn expiry_and_session_removal_release_only_exclusively_owned_bytes() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let one = Scope::create(&db, "/one")?;
    let two = Scope::create(&db, "/two")?;
    db.begin_code_execution(&one.entry("one"))?;
    db.begin_code_execution(&two.entry("two"))?;
    let old = db.put_blob(b"old")?;
    for bytes in ["old", "snapshot", "diff", "expired"] {
        db.put_code_artifact("one", bytes.as_bytes())?;
    }
    let snapshot = db.put_blobs_batch(&[b"snapshot".to_vec()])?;
    let diff = db.put_blob(b"diff")?;
    let expired = db.put_code_artifact("one", b"shared")?;
    let live = db.put_code_artifact("two", b"shared")?;
    db.with_write(|conn| {
        assert_eq!(
            conn.execute(
                "UPDATE code_artifacts SET expires_at=0 WHERE execution_id='one'
                              AND expires_at-created_at=86400000",
                []
            )?,
            5
        );
        Ok(())
    })?;
    assert!(db.get_code_artifact("one", &expired).is_err());
    db.put_code_artifact("two", b"new")?;
    assert_eq!(db.get_code_artifact("two", &live)?, b"shared");
    db.with_write(|conn| {
        let count = |sql| conn.query_row::<i64, _, _>(sql, [], |row| row.get(0));
        assert_eq!(count("SELECT COUNT(*) FROM node_artifacts")?, 0);
        assert_eq!(count("SELECT COUNT(*) FROM blob_store")?, 5);
        conn.execute("DELETE FROM threads WHERE id=?1", [&two.thread])?;
        assert_eq!(count("SELECT COUNT(*) FROM code_artifacts")?, 0);
        assert_eq!(count("SELECT COUNT(*) FROM blob_store")?, 3);
        Ok(())
    })?;
    assert_eq!(db.get_blob(&old)?, b"old");
    assert_eq!(db.get_blob(&snapshot[0])?, b"snapshot");
    assert_eq!(db.get_blob(&diff)?, b"diff");
    Ok(())
}

#[test]
fn quotas_charge_logical_bytes_across_executions_and_release_on_expiry() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let one = Scope::create(&db, "/one")?;
    let two = Scope::create(&db, "/two")?;
    let bytes = vec![7; 4 * 1024 * 1024];
    for i in 0..8 {
        let id = format!("execution{i}");
        db.begin_code_execution(&one.entry(&id))?;
        if i == 0 {
            assert!(
                db.put_code_artifact(&id, &vec![0; bytes.len() + 1])
                    .is_err()
            );
        }
        for _ in 0..4 {
            db.put_code_artifact(&id, &bytes)?;
        }
        assert!(db.put_code_artifact(&id, b"x").is_err());
    }
    db.begin_code_execution(&one.entry("full"))?;
    assert!(db.put_code_artifact("full", b"x").is_err());
    db.begin_code_execution(&two.entry("other"))?;
    db.put_code_artifact("other", b"independent")?;
    for _ in 1..17 {
        db.put_code_artifact("other", b"")?;
    }
    assert!(db.put_code_artifact("other", b"").is_err());
    db.with_write(|conn| {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM blob_store", [], |row| row.get(0))?;
        assert_eq!(count, 3);
        conn.execute(
            "UPDATE code_artifacts SET expires_at=0 WHERE execution_id='execution0'",
            [],
        )?;
        Ok(())
    })?;
    db.put_code_artifact("full", b"x")?;
    Ok(())
}

#[test]
fn upgrade_preserves_legacy_blobs_and_two_writers_cannot_replay()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("code.sqlite");
    let hash = sha256_hex(b"legacy");
    {
        let conn = rusqlite::Connection::open(&path)?;
        conn.execute_batch(
            "CREATE TABLE blob_store (hash TEXT PRIMARY KEY NOT NULL,
            size_bytes INTEGER NOT NULL, content BLOB NOT NULL, created_at INTEGER NOT NULL)",
        )?;
        conn.execute(
            "INSERT INTO blob_store VALUES (?1,6,?2,0)",
            rusqlite::params![hash, b"legacy"],
        )?;
    }
    let db = Store::open(&path)?;
    let scope = Scope::create(&db, "/one")?;
    let peer = Store::open(&path)?;
    let barrier = std::sync::Barrier::new(2);
    let winner = std::thread::scope(|threads| -> Result<_, Box<dyn std::error::Error>> {
        let writers = [(&db, "one"), (&peer, "two")].map(|(store, id)| {
            let entry = NewCodeExecution {
                request_hash: "same",
                ..scope.entry(id)
            };
            let start = &barrier;
            threads.spawn(move || {
                start.wait();
                (id, store.begin_code_execution(&entry))
            })
        });
        let mut winners = Vec::new();
        for writer in writers {
            let (id, outcome) = writer.join().map_err(|_| "writer failed")?;
            match outcome {
                Ok(()) => winners.push(id),
                Err(DbError::Conflict(_)) => (),
                Err(error) => return Err(error.into()),
            }
        }
        assert_eq!(winners.len(), 1);
        Ok(winners[0])
    })?;
    let id = db.put_code_artifact(winner, b"legacy")?;
    assert_eq!(peer.get_code_artifact(winner, &id)?, b"legacy");
    peer.finish_code_execution(winner, "ok", 0, 6, false)?;
    db.with_write(|conn| {
        conn.execute("UPDATE code_artifacts SET expires_at=0", [])?;
        Ok(())
    })?;
    drop(db);
    drop(peer);
    let reopened = Store::open(&path)?;
    assert!(matches!(
        reopened.begin_code_execution(&NewCodeExecution {
            request_hash: "same",
            ..scope.entry("three")
        }),
        Err(DbError::Conflict(_))
    ));
    assert!(reopened.get_code_artifact(winner, &id).is_err());
    assert_eq!(reopened.get_blob(&hash)?, b"legacy");
    Ok(())
}

#[test]
fn pages_are_audited_bounded_and_aligned() -> DbResult<()> {
    let db = Store::open_in_memory()?;
    let scope = Scope::create(&db, "/one")?;
    db.begin_code_execution(&scope.entry("one"))?;
    let id = db.put_code_artifact("one", "中".repeat(24000).as_bytes())?;
    assert!(db.read_code_page("one", &id, 1, 0).is_err());
    db.link_code_call("one", 1, &scope.audit(&db)?, "args", "schema")?;
    let (text, end) = db.read_code_page("one", &id, 1, 0)?;
    assert_eq!(text.len(), 65535);
    assert!(!end);
    assert!(db.read_code_page("one", &id, 1, 65536).is_err());
    assert!(db.read_code_page("one", &id, 1, usize::MAX).is_err());
    let (last, end) = db.read_code_page("one", &id, 1, text.len())?;
    assert!(end);
    assert_eq!(last.len() + text.len(), 72000);
    db.with_read(|conn| {
        let count: i64 = conn.query_row("SELECT count(*) FROM code_artifact_reads", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 2);
        Ok(())
    })
}
