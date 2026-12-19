pub mod store;

pub use store::{
    AttentionOutboxEntry, BeginResolveOutcome, CreateAskOutcome, DbError, DbResult,
    NewAttentionItem, Store,
};

#[cfg(test)]
mod tests {
    use legato_protocol::{
        AttentionAskMode, AttentionAskParams, AttentionAskStatus, AttentionDecisionAction,
        AttentionDeliveryState, AttentionKind, AttentionLane, AttentionListParams,
        AttentionResolveParams, AttentionStatus, AttentionSummaryState, IsolationMode,
        MessageRole, NodeKind, NodeStatus, NoteDeliveryMode, PatchFileSummary, PushEvent,
        RuleCategory, RuleScope, RunShape, RunStatus, WorkspaceMode,
    };

    use super::*;

    #[test]
    fn schema_creates_exactly_18_core_tables() -> DbResult<()> {
        let store = Store::open_in_memory()?;
        let tables = store.list_core_tables()?;
        assert_eq!(tables.len(), 18, "tables: {tables:?}");
        assert_eq!(
            tables,
            vec![
                "attention_items",
                "attention_messages",
                "attention_outbox",
                "blob_store",
                "events",
                "mcp_audit_logs",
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
    fn crud_fts_blob_dedup_attention_bus_and_event_replay() -> DbResult<()> {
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

        // Messages + FTS5 + CJK search + tagged follow-up non-pollution of last_assistant_agent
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
        assert_eq!(
            store.last_assistant_agent(&thread.id)?.as_deref(),
            Some("claude")
        );
        store.append_tagged_message(
            &thread.id,
            None,
            None,
            MessageRole::Assistant,
            Some("codex"),
            "这是旁路追问回答。",
            Some("followup_answer"),
        )?;
        assert_eq!(
            store.last_assistant_agent(&thread.id)?.as_deref(),
            Some("claude"),
            "tagged followup answer must never alter last_assistant_agent"
        );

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
            "Ship Attention Bus",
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

        let updated_run = store.update_run_status(
            &run.id,
            RunStatus::Succeeded,
            Some("Plan complete"),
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

        // Attention Bus: create -> ask (bypass) -> complete ask -> resolve (idempotent + conflict) -> outbox delivery
        let item = store.create_attention_item(NewAttentionItem {
            kind: AttentionKind::HumanGate,
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            thread_id: thread.id.clone(),
            thread_title: thread.title.clone(),
            run_id: Some(run.id.clone()),
            node_id: Some(node.id.clone()),
            agent_id: Some("claude".to_owned()),
            slot_key: Some("claude::native_official".to_owned()),
            slot_label: Some("Claude Code · 官方登录".to_owned()),
            group_key: Some(run.id.clone()),
            title: "Apply verified patch?".to_owned(),
            question: "1 file changed, all checks green".to_owned(),
            consequence: "Applies patch to workspace".to_owned(),
            evidence_json: "{}".to_owned(),
            options: Vec::new(),
            original_input: "Ship Attention Bus".to_owned(),
            summary: None,
            summary_state: AttentionSummaryState::None,
            resolver_ref: Some(node.id.clone()),
        })?;
        assert_eq!(store.count_actionable_attention()?, 1);
        assert_eq!(item.version, 1);

        // Follow-up ask (idempotent by client_request_id)
        let ask_params = AttentionAskParams {
            item_id: item.id.clone(),
            expected_version: 1,
            client_request_id: "ask_req_1".to_owned(),
            question: "Can this patch be rolled back?".to_owned(),
        };
        let ask_res = store.create_attention_ask(
            &ask_params,
            Some("claude"),
            Some("claude::native_official"),
            AttentionAskMode::Bypass,
        )?;
        let msg_id = match ask_res {
            CreateAskOutcome::Created { item: updated, message } => {
                assert_eq!(updated.status, AttentionStatus::Asking);
                assert_eq!(updated.version, 2);
                message.id
            }
            other => return Err(DbError::NotFound(format!("expected Created, got {other:?}"))),
        };
        // Duplicate ask with same client_request_id replays idempotently
        let ask_replay = store.create_attention_ask(
            &ask_params,
            Some("claude"),
            Some("claude::native_official"),
            AttentionAskMode::Bypass,
        )?;
        assert!(matches!(ask_replay, CreateAskOutcome::IdempotentReplay { .. }));

        // Complete ask -> item returns to pending (version 3)
        let (after_ask, done_msg) = store.complete_attention_ask(
            &msg_id,
            AttentionAskStatus::Answered,
            Some("Yes, pre-run snapshot rollback is available."),
            Some("bypass_1"),
        )?;
        assert_eq!(after_ask.status, AttentionStatus::Pending);
        assert_eq!(after_ask.version, 3);
        assert_eq!(done_msg.status, AttentionAskStatus::Answered);

        // Stale expected_version returns Conflict with latest item
        let conflict = store.begin_attention_resolve(
            &AttentionResolveParams {
                item_id: item.id.clone(),
                expected_version: 1,
                client_request_id: "resolve_stale".to_owned(),
                action: AttentionDecisionAction::Allow,
                selected_option_ids: Vec::new(),
                answer_text: None,
                note: None,
                chosen_node_id: None,
                decided_by: Some("user".to_owned()),
            },
            NoteDeliveryMode::None,
        )?;
        assert!(matches!(
            conflict,
            BeginResolveOutcome::Conflict { ref latest_item } if latest_item.version == 3
        ));

        // Valid resolve -> awaiting_delivery + outbox queued
        let resolve_params = AttentionResolveParams {
            item_id: item.id.clone(),
            expected_version: 3,
            client_request_id: "resolve_req_1".to_owned(),
            action: AttentionDecisionAction::Allow,
            selected_option_ids: Vec::new(),
            answer_text: None,
            note: Some("Proceed cleanly".to_owned()),
            chosen_node_id: None,
            decided_by: Some("user".to_owned()),
        };
        let outbox_id = match store.begin_attention_resolve(
            &resolve_params,
            NoteDeliveryMode::InlineWithResponse,
        )? {
            BeginResolveOutcome::Accepted {
                item: awaiting,
                outbox_id,
                ..
            } => {
                assert_eq!(awaiting.status, AttentionStatus::AwaitingDelivery);
                assert_eq!(awaiting.delivery_state, AttentionDeliveryState::Queued);
                outbox_id
            }
            other => return Err(DbError::NotFound(format!("expected Accepted, got {other:?}"))),
        };
        // Duplicate resolve with same client_request_id -> IdempotentReplay
        assert!(matches!(
            store.begin_attention_resolve(&resolve_params, NoteDeliveryMode::InlineWithResponse)?,
            BeginResolveOutcome::IdempotentReplay { .. }
        ));

        // Mark outbox delivered -> resolved!
        let delivered = store.mark_outbox_delivered(&outbox_id, &item.id)?;
        assert_eq!(delivered.status, AttentionStatus::Resolved);
        assert_eq!(delivered.delivery_state, AttentionDeliveryState::Delivered);
        assert_eq!(store.count_actionable_attention()?, 0);

        // Activity item does NOT count in actionable badge, counts in unread_activity
        let activity = store.create_attention_item(NewAttentionItem {
            kind: AttentionKind::RunCompleted,
            workspace_id: ws.id.clone(),
            workspace_name: ws.name.clone(),
            thread_id: thread.id.clone(),
            thread_title: thread.title.clone(),
            run_id: Some(run.id.clone()),
            node_id: None,
            agent_id: Some("claude".to_owned()),
            slot_key: Some("claude::native_official".to_owned()),
            slot_label: Some("Claude Code · 官方登录".to_owned()),
            group_key: None,
            title: "Run finished".to_owned(),
            question: String::new(),
            consequence: String::new(),
            evidence_json: "{}".to_owned(),
            options: Vec::new(),
            original_input: "Ship Attention Bus".to_owned(),
            summary: None,
            summary_state: AttentionSummaryState::Summarizing,
            resolver_ref: None,
        })?;
        assert_eq!(store.count_actionable_attention()?, 0);
        assert_eq!(store.count_unread_activity()?, 1);
        let (marked, rem) = store.mark_attention_read(std::slice::from_ref(&activity.id))?;
        assert_eq!(marked, 1);
        assert_eq!(rem, 0);

        // Durable PushEvent replay
        let s1 = store.persist_push_event(
            Some(&run.id),
            None,
            Some(&thread.id),
            &PushEvent::AttentionChanged(delivered.clone()),
        )?;
        let s2 = store.persist_push_event(
            None,
            None,
            Some(&thread.id),
            &PushEvent::AttentionChanged(activity.clone()),
        )?;
        assert!(s2 > s1);
        let replay = store.replay_push_events(s1, 100)?;
        assert!(!replay.needs_snapshot);
        assert_eq!(replay.events.len(), 1);
        assert_eq!(replay.events[0].seq, s2);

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

        // Global listing across lanes
        let activity_list = store.list_attention_items(&AttentionListParams {
            lane: Some(AttentionLane::Activity),
            workspace_id: None,
            thread_id: None,
            status: None,
            include_resolved: true,
        })?;
        assert_eq!(activity_list.len(), 1);

        // Cascade delete workspace cleans threads/runs/messages/attention
        assert!(store.delete_workspace(&ws.id)?);
        assert!(store.list_threads(None, true)?.is_empty());
        assert_eq!(store.count_actionable_attention()?, 0);

        Ok(())
    }

    #[test]
    fn migrates_legacy_approvals_and_events_tables_seamlessly() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("legacy.db");
        {
            let conn = rusqlite::Connection::open(&db_path)?;
            conn.execute_batch(
                "CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, root_path TEXT NOT NULL UNIQUE, mode TEXT NOT NULL, default_isolation TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE projects (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE, git_remote TEXT, default_branch TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE threads (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, project_id TEXT, title TEXT NOT NULL, mode TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0, active_run_id TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE runs (id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, shape TEXT NOT NULL, status TEXT NOT NULL, isolation_mode TEXT NOT NULL, prompt TEXT NOT NULL, primary_agent_id TEXT, workflow_def_id TEXT, base_snapshot_id TEXT, summary_md TEXT, error_code TEXT, error_detail TEXT, started_at INTEGER, finished_at INTEGER, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 CREATE TABLE run_nodes (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_key TEXT NOT NULL, kind TEXT NOT NULL, label TEXT NOT NULL, agent_id TEXT, model TEXT, status TEXT NOT NULL, deps_json TEXT NOT NULL, worktree_path TEXT, input_text TEXT, output_md TEXT NOT NULL, exit_code INTEGER, tokens_in INTEGER NOT NULL, tokens_out INTEGER NOT NULL, cost_usd REAL NOT NULL, error_code TEXT, started_at INTEGER, finished_at INTEGER);
                 CREATE TABLE messages (id TEXT PRIMARY KEY, thread_id TEXT NOT NULL, run_id TEXT, node_id TEXT, role TEXT NOT NULL, agent_id TEXT, content_md TEXT NOT NULL, created_at INTEGER NOT NULL);
                 CREATE TABLE events (seq INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, node_id TEXT, thread_id TEXT NOT NULL, event_type TEXT NOT NULL, payload_json TEXT NOT NULL, created_at INTEGER NOT NULL);
                 CREATE TABLE approvals (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, node_id TEXT, thread_id TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, summary TEXT NOT NULL, workspace_label TEXT NOT NULL, payload_json TEXT NOT NULL, status TEXT NOT NULL, decision_json TEXT, decided_by TEXT, created_at INTEGER NOT NULL, resolved_at INTEGER);
                 INSERT INTO workspaces VALUES ('ws_1', 'Legacy WS', '/tmp/legacy', 'engineering', 'direct_snapshot', 1, 1);
                 INSERT INTO threads VALUES ('thr_1', 'ws_1', NULL, 'Legacy Thread', 'engineering', 0, 0, NULL, 1, 1);
                 INSERT INTO runs VALUES ('run_1', 'thr_1', 'dag', 'waiting_approval', 'direct_snapshot', 'Old prompt', 'claude', NULL, NULL, NULL, NULL, NULL, 1, NULL, 1, 1);
                 INSERT INTO approvals VALUES ('appr_old', 'run_1', NULL, 'thr_1', 'human_gate', 'Old Gate', 'Approve deploy', 'Legacy WS', '{}', 'pending', NULL, NULL, 100, NULL);
                 INSERT INTO events (run_id, node_id, thread_id, event_type, payload_json, created_at) VALUES ('run_1', NULL, 'thr_1', 'legacy_ev', '{}', 50);",
            )?;
        }

        let store = Store::open(&db_path)?;
        let tables = store.list_core_tables()?;
        assert!(!tables.iter().any(|t| t == "approvals"));
        assert!(tables.iter().any(|t| t == "attention_items"));

        let migrated = store.get_attention_item("appr_old")?;
        assert_eq!(migrated.kind, AttentionKind::HumanGate);
        assert_eq!(migrated.status, AttentionStatus::Pending);
        assert_eq!(migrated.workspace_id, "ws_1");
        assert_eq!(migrated.original_input, "Old prompt");

        // Verify global event (NULL run_id & thread_id) now succeeds on migrated events table!
        let seq = store.persist_push_event(
            None,
            None,
            None,
            &PushEvent::AttentionChanged(migrated),
        )?;
        assert!(seq >= 2);
        Ok(())
    }
}
