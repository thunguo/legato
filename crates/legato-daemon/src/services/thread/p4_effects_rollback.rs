use legato_db::{EffectScope, ExternalOperation, Store};
use legato_protocol::{
    ExternalSideEffectStatus as Status, IsolationMode, MessageRole, NodeKind, RollbackMode,
    RunShape, ThreadRollbackParams, ThreadRollbackResult, WorkspaceMode,
};

use super::{EventPublisher, RollbackContext};

#[tokio::test]
async fn preview_is_read_only_and_each_mode_reports_irreversible_writes()
-> Result<(), Box<dyn std::error::Error>> {
    for mode in [
        RollbackMode::CodeOnlyKeepMemory,
        RollbackMode::CodeAndChat,
        RollbackMode::ForkThread,
    ] {
        let db = Store::open_in_memory()?;
        let (tx, _) = tokio::sync::broadcast::channel(32);
        let publisher = EventPublisher::new(db.clone(), tx);
        let service = RollbackContext {
            store: &db,
            publisher: &publisher,
        };
        let dir = tempfile::tempdir()?;
        // A nonexistent root avoids Git fingerprint probes during code-only rollback.
        let root = dir.path().join("absent");
        let ws = db.create_workspace(
            "ws",
            &root.to_string_lossy(),
            WorkspaceMode::Engineering,
            IsolationMode::WorktreeCow,
        )?;
        let thread = db.create_thread(&ws.id, None, "thread", ws.mode)?;
        let run = db.create_run(
            &thread.id,
            RunShape::Dag,
            IsolationMode::WorktreeCow,
            "publish",
            None,
            None,
        )?;
        let node = db.create_run_node(
            &run.id,
            "publish",
            NodeKind::Agent,
            "Publish",
            None,
            None,
            &[],
            None,
        )?;
        db.append_message(
            &thread.id,
            Some(&run.id),
            None,
            MessageRole::User,
            None,
            "publish",
        )?;
        let params = ThreadRollbackParams {
            thread_id: thread.id.clone(),
            target_run_id: run.id.clone(),
            mode,
        };
        let scope = EffectScope::Node {
            run_id: &run.id,
            node_id: &node.id,
            attempt_epoch: node.attempt_epoch,
        };
        let first =
            db.begin_external_side_effect(scope, ExternalOperation::McpWrite("chat__send"), None)?;
        db.finish_external_side_effect(&first, Status::Completed)?;
        let before = db.list_messages(&thread.id)?;
        let seq = publisher.latest_seq();
        let preview = service.preview(params.clone()).await?;
        assert_eq!(preview.mode, mode);
        assert_eq!(
            preview.irreversible_side_effects,
            [db.external_side_effect(&first)?]
        );
        assert_eq!(seq, publisher.latest_seq());
        assert_eq!(db.list_messages(&thread.id)?, before);
        let late = db.begin_external_side_effect(scope, ExternalOperation::GitPush, None)?;
        let result = service.rollback(params).await?;
        assert_eq!(result.mode, mode);
        assert_eq!(
            result.irreversible_side_effects,
            [
                db.external_side_effect(&first)?,
                db.external_side_effect(&late)?
            ]
        );
        let destination = result.forked_thread_id.as_ref().unwrap_or(&thread.id);
        let messages = db.list_messages(destination)?;
        let receipt = messages
            .iter()
            .find(|msg| msg.tag.as_deref() == Some("rollback_notice"))
            .ok_or("missing receipt")?;
        assert!(receipt.content_md.contains(&first) && receipt.content_md.contains(&late));
        assert!(receipt.content_md.contains("结果未确认"));
        if mode == RollbackMode::ForkThread {
            assert_ne!(destination, &thread.id);
            assert_eq!(db.list_messages(&thread.id)?, before);
            assert!(receipt.run_id.is_none());
        }
        assert_eq!(db.external_side_effect(&first)?.status, Status::Completed);
        assert_eq!(db.external_side_effect(&late)?.status, Status::Pending);
        let mut legacy = serde_json::to_value(&result)?;
        legacy
            .as_object_mut()
            .ok_or("missing object")?
            .remove("irreversible_side_effects");
        assert!(
            serde_json::from_value::<ThreadRollbackResult>(legacy)?
                .irreversible_side_effects
                .is_empty()
        );
    }
    Ok(())
}
