pub mod store;

pub use store::{DbError, DbResult, Store};

#[cfg(test)]
mod tests {
    use legato_protocol::{
        ApprovalKind, ApprovalStatus, IsolationMode, MessageRole, NodeKind, NodeStatus,
        PatchFileSummary, RuleCategory, RuleScope, RunShape, RunStatus, WorkspaceMode,
    };

    use super::*;

    #[test]
    fn schema_creates_exactly_15_core_tables() -> DbResult<()> {
        let store = Store::open_in_memory()?;
        let tables = store.list_core_tables()?;
        assert_eq!(tables.len(), 15, "tables: {tables:?}");
        assert_eq!(
            tables,
            vec![
                "approvals",
                "blob_store",
                "events",
                "messages",
                "native_bindings",
                "patches",
                "projects",
                "review_comments",
                "rules_memory",
                "run_nodes",
                "runs",
                "snapshots",
                "threads",
                "workflow_defs",
                "workspaces",
            ]
        );
        Ok(())
    }

    #[test]
    fn crud_fts_blob_dedup_and_approval_idempotency() -> DbResult<()> {
        let store = Store::open_in_memory()?;

        let ws = store.create_workspace(
            "Legato Repo",
            "/tmp/legato-v2",
            WorkspaceMode::Engineering,
            IsolationMode::WorktreeCow,
        )?;
        let proj = store.create_project(
            &ws.id,
            "legato",
            "/tmp/legato-v2",
            Some("git@github.com:example/legato.git"),
            Some("v2"),
        )?;
        let thread = store.create_thread(
            &ws.id,
            Some(&proj.id),
            "Refactor daemon transport",
            WorkspaceMode::Engineering,
        )?;

        // Messages + FTS5 + CJK search
        store.append_message(
            &thread.id,
            None,
            None,
            MessageRole::User,
            None,
            "Please replace polling with Unix Domain Socket push streaming.",
        )?;
        store.append_message(
            &thread.id,
            None,
            None,
            MessageRole::Assistant,
            Some("claude"),
            "已完成推送事件流设计，零轮询延迟。",
        )?;

        let en_hits = store.search_messages("Socket", 10)?;
        assert_eq!(en_hits.len(), 1);
        assert_eq!(en_hits[0].thread_id, thread.id);

        let zh_hits = store.search_messages("零轮询", 10)?;
        assert_eq!(zh_hits.len(), 1);

        // Run & RunNode
        let run = store.create_run(
            &thread.id,
            RunShape::Dag,
            IsolationMode::WorktreeCow,
            "Ship M0",
            Some("claude"),
            None,
        )?;
        let node = store.create_run_node(
            &run.id,
            "plan",
            NodeKind::Agent,
            "Plan",
            Some("claude"),
            Some("claude-sonnet"),
            &[],
            Some("Analyze requirements"),
        )?;
        let updated_node = store.update_run_node(
            &node.id,
            NodeStatus::Succeeded,
            Some("Plan ready."),
            Some(0),
            Some(120),
            Some(45),
            None,
        )?;
        assert_eq!(updated_node.status, NodeStatus::Succeeded);
        assert_eq!(updated_node.output_md, "Plan ready.");

        let updated_run = store.update_run_status(
            &run.id,
            RunStatus::Succeeded,
            Some("M0 plan complete"),
            None,
            None,
        )?;
        assert_eq!(updated_run.status, RunStatus::Succeeded);

        // Snapshot, Event, Blob deduplication, Patch & ReviewComment
        let snap_id =
            store.create_snapshot(&thread.id, Some(&run.id), "pre_run", Some("abc123"), "{}")?;
        assert!(snap_id.starts_with("snap_"));
        let seq = store.append_event(&run.id, Some(&node.id), &thread.id, "node_done", "{}")?;
        assert!(seq >= 1);

        let diff = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n";
        let h1 = store.put_blob(diff.as_bytes())?;
        let h2 = store.put_blob(diff.as_bytes())?;
        assert_eq!(h1, h2);
        assert_eq!(store.get_blob(&h1)?, diff.as_bytes());

        let patch = store.create_patch(
            &run.id,
            Some(&node.id),
            &thread.id,
            "Add push streaming",
            "Replaces 250ms polling with UDS push events",
            Some("v2"),
            Some("legato/push"),
            None,
            diff,
            &[PatchFileSummary {
                path: "src/lib.rs".to_owned(),
                additions: 1,
                deletions: 1,
                status: "modified".to_owned(),
            }],
        )?;
        let comment =
            store.add_review_comment(&patch.id, "src/lib.rs", 1, "user", "Looks clean")?;
        assert_eq!(store.list_review_comments(&patch.id)?.len(), 1);
        assert_eq!(comment.line_number, 1);

        // Approval idempotency
        let appr = store.create_approval(
            &run.id,
            Some(&node.id),
            &thread.id,
            ApprovalKind::HumanGate,
            "Apply verified patch?",
            "1 file changed, all checks green",
            "Legato Repo · v2",
            "{}",
        )?;
        assert_eq!(store.count_pending_approvals()?, 1);
        let resolved = store.resolve_approval(&appr.id, true, r#"{"approve":true}"#, "user")?;
        assert_eq!(resolved.status, ApprovalStatus::Approved);
        assert_eq!(store.count_pending_approvals()?, 0);

        let second = store.resolve_approval(&appr.id, false, r#"{"approve":false}"#, "user");
        assert!(matches!(second, Err(DbError::ApprovalAlreadyResolved(_))));

        // Rules, Native Binding & Workflow
        let rule = store.upsert_rule(
            None,
            RuleScope::Project,
            Some(&proj.id),
            RuleCategory::Instruction,
            "No unwrap in prod",
            "Always propagate errors cleanly.",
            true,
            Some(&run.id),
        )?;
        assert_eq!(
            store.list_rules(Some(RuleScope::Project), Some(&proj.id))?,
            vec![rule]
        );

        store.upsert_native_binding(&thread.id, "claude", "sess_42", "/tmp/legato-v2", "{}")?;
        assert_eq!(
            store
                .get_native_session_id(&thread.id, "claude")?
                .as_deref(),
            Some("sess_42")
        );

        let wf = store.save_workflow(
            None,
            Some(&ws.id),
            "Nightly Check",
            "Run checks",
            "name: Nightly Check\nnodes: []\n",
            Some("0 3 * * *"),
            true,
        )?;
        assert_eq!(store.list_workflows()?.len(), 1);
        assert_eq!(wf.schedule_cron.as_deref(), Some("0 3 * * *"));

        // Cascade delete workspace cleans threads/runs/messages
        assert!(store.delete_workspace(&ws.id)?);
        assert!(store.list_threads(None, true)?.is_empty());

        Ok(())
    }
}
