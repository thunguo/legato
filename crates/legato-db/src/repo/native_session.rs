use rusqlite::{OptionalExtension, params};

use crate::{DbError, DbResult, Store};

impl Store {
    /// The node owns the in-flight ID. Thread bindings only describe completed turns.
    pub fn run_node_native_session(&self, node_id: &str) -> DbResult<Option<String>> {
        self.with_read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT native_session_id FROM run_nodes WHERE id=?1",
                    [node_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
        })
    }

    /// Only restore into the same agent/provider slot and the same retained workspace.
    pub fn run_node_native_session_for_slot(
        &self,
        node_id: &str,
        slot_key: &str,
        cwd: &str,
    ) -> DbResult<Option<String>> {
        self.with_read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT native_session_id FROM run_nodes WHERE id=?1
                     AND native_session_slot_key=?2 AND native_session_cwd=?3
                     AND length(trim(native_session_id)) > 0",
                    params![node_id, slot_key, cwd],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// A fresh attempt clears any previous ID until its adapter acquires a session.
    /// Late protocol messages must never replace an interrupted or newer checkpoint.
    pub fn set_run_node_native_session(
        &self,
        node_id: &str,
        attempt_epoch: i64,
        slot_key: &str,
        cwd: &str,
        session_id: Option<&str>,
    ) -> DbResult<()> {
        let session_id = session_id.filter(|id| !id.trim().is_empty());
        self.with_write(|conn| {
            let changed = conn.execute(
                "UPDATE run_nodes SET native_session_id=?1, native_session_slot_key=?2,
                     native_session_cwd=?3 WHERE id=?4 AND attempt_epoch=?5
                     AND status IN ('running','waiting_approval')",
                params![session_id, slot_key, cwd, node_id, attempt_epoch],
            )?;
            if changed != 1 {
                return Err(DbError::Conflict(format!(
                    "native session attempt expired for {node_id}"
                )));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use legato_protocol::{IsolationMode, NodeKind, NodeStatus, RunShape, WorkspaceMode};

    #[test]
    fn native_session_survives_restart_without_promoting_partial_turns()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("store.sqlite");
        let store = Store::open(&path)?;
        let mode = WorkspaceMode::Engineering;
        let isolation = IsolationMode::DirectSnapshot;
        let ws = store.create_workspace("test", "/repo", mode, isolation)?;
        let thread = store.create_thread(&ws.id, None, "test", mode)?;
        let run = store.create_run(&thread.id, RunShape::Compare, isolation, "test", None, None)?;
        let slot = "codex::native_official";
        let mut ids = Vec::new();
        for key in ["left", "right"] {
            let node = store.create_run_node(
                &run.id,
                key,
                NodeKind::Agent,
                key,
                Some("codex"),
                None,
                &[],
                None,
            )?;
            store.update_run_node(&node.id, NodeStatus::Running, None, None, None, None, None)?;
            store.set_run_node_native_session(
                &node.id,
                node.attempt_epoch,
                slot,
                "/repo",
                Some(key),
            )?;
            ids.push(node.id);
        }
        drop(store);
        let store = Store::open(&path)?;
        assert_eq!(
            store.run_node_native_session(&ids[0])?.as_deref(),
            Some("left")
        );
        assert_eq!(
            store
                .run_node_native_session_for_slot(&ids[1], slot, "/repo")?
                .as_deref(),
            Some("right")
        );
        assert_eq!(store.get_native_session_id(&thread.id, "codex")?, None);
        assert_eq!(
            store.run_node_native_session_for_slot(&ids[0], "codex::gateway::other", "/repo")?,
            None
        );
        assert_eq!(
            store.run_node_native_session_for_slot(&ids[0], slot, "/other")?,
            None
        );
        let node = store.advance_node_attempt_epoch(&ids[0])?;
        assert!(matches!(
            store.set_run_node_native_session(
                &node.id,
                node.attempt_epoch - 1,
                slot,
                "/repo",
                Some("late")
            ),
            Err(DbError::Conflict(_))
        ));
        assert_eq!(store.run_node_native_session(&node.id)?, None);
        store.set_run_node_native_session(
            &node.id,
            node.attempt_epoch,
            slot,
            "/repo",
            Some("new"),
        )?;
        store.set_run_node_native_session(&node.id, node.attempt_epoch, slot, "/repo", None)?;
        assert_eq!(store.run_node_native_session(&node.id)?, None);
        let interrupted = store.reconcile_interrupted_runs()?;
        assert_eq!(interrupted.len(), 1);
        let node = store.get_run_node(&ids[1])?;
        assert_eq!(node.status, NodeStatus::Interrupted);
        assert!(matches!(
            store.set_run_node_native_session(
                &node.id,
                node.attempt_epoch,
                slot,
                "/repo",
                Some("late")
            ),
            Err(DbError::Conflict(_))
        ));
        let session = store.run_node_native_session(&node.id)?;
        assert_eq!(session.as_deref(), Some("right"));
        let checkpoint = legato_protocol::RunResumeCheckpoint {
            run_id: run.id.clone(),
            run_epoch: interrupted[0].run_epoch,
            worktree_path: None,
            partial_diff_blob_hash: None,
            native_session_id: session.clone(),
            interrupted_node_keys: vec!["left".to_owned(), "right".to_owned()],
            nodes: store
                .list_run_nodes_for_run(&run.id)?
                .into_iter()
                .map(|branch| {
                    Ok(legato_protocol::NodeResumeCheckpoint {
                        node_key: branch.node_key,
                        worktree_path: None,
                        partial_diff_blob_hash: None,
                        native_session_id: store.run_node_native_session(&branch.id)?,
                    })
                })
                .collect::<DbResult<Vec<_>>>()?,
        };
        assert!(store.save_resume_checkpoint(&checkpoint)?);
        store.claim_interrupted_run(&run.id, checkpoint.run_epoch, None)?;
        assert_eq!(
            store.run_node_native_session_for_slot(&node.id, slot, "/repo")?,
            session
        );
        assert_eq!(store.run_node_native_session(&ids[0])?, None);
        // A later retry in a resumed run starts fresh, even if interrupted again
        // between scheduling and adapter launch.
        store.reset_run_node_for_resume(&node.id, None)?;
        assert_eq!(store.run_node_native_session(&node.id)?, None);
        Ok(())
    }

    #[test]
    fn native_session_columns_migrate_idempotently() -> DbResult<()> {
        let conn = rusqlite::Connection::open_in_memory()?;
        crate::migrations::initialize_schema(&conn)?;
        conn.execute_batch(
            "DROP TRIGGER run_nodes_reset_native_session;
            ALTER TABLE run_nodes DROP COLUMN native_session_id;
            ALTER TABLE run_nodes DROP COLUMN native_session_slot_key;
            ALTER TABLE run_nodes DROP COLUMN native_session_cwd;",
        )?;
        crate::migrations::initialize_schema(&conn)?;
        crate::migrations::initialize_schema(&conn)?;
        conn.prepare(
            "SELECT native_session_id, native_session_slot_key, native_session_cwd FROM run_nodes",
        )?;
        Ok(())
    }
}
