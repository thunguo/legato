use legato_protocol::{
    AttentionAskMode, AttentionAskParams, AttentionAskStatus, AttentionDecisionAction,
    AttentionDeliveryState, AttentionKind, AttentionLane, AttentionListParams,
    AttentionResolveParams, AttentionStatus, AttentionSummaryState, IsolationMode, MessageRole,
    NodeKind, NodeStatus, NoteDeliveryMode, PatchFileSummary, PushEvent, RuleCategory, RuleScope,
    RunShape, RunStatus, TitleSource, WorkspaceMode,
};

use super::*;

#[test]
fn schema_creates_core_tables_including_memory_items_and_revisions() -> DbResult<()> {
    let store = Store::open_in_memory()?;
    let tables = store.list_core_tables()?;
    assert_eq!(tables.len(), 47, "tables: {tables:?}");
    assert_eq!(
        tables,
        vec![
            "attention_items",
            "attention_messages",
            "attention_outbox",
            "blob_store",
            "budget_incidents",
            "budget_policies",
            "budget_usage_ledger",
            "code_artifact_reads",
            "code_artifacts",
            "code_calls",
            "code_executions",
            "context_receipts",
            "custom_acp_harnesses",
            "discussion_rooms",
            "events",
            "external_side_effects",
            "mcp_audit_logs",
            "mcp_tool_schemas",
            "memory_auto_settings",
            "memory_items",
            "memory_revisions",
            "messages",
            "native_bindings",
            "node_artifacts",
            "patches",
            "pending_ledger_updates",
            "plan_comments",
            "policy_rules",
            "projects",
            "review_comments",
            "room_messages",
            "run_boards",
            "run_nodes",
            "runs",
            "session_goals",
            "snapshots",
            "sub_runs",
            "thread_ledgers",
            "thread_message_queue",
            "thread_stage_summaries",
            "threads",
            "workflow_defs",
            "workflow_frozen_defs",
            "workspace_harness_permissions",
            "workspace_policy_settings",
            "workspaces",
            "worktree_leases",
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
    let comment = store.add_review_comment(&patch.id, "src/lib.rs", 1, "user", "Looks clean")?;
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
        CreateAskOutcome::Created {
            item: updated,
            message,
        } => {
            assert_eq!(updated.status, AttentionStatus::Asking);
            assert_eq!(updated.version, 2);
            message.id
        }
        other => {
            return Err(DbError::NotFound(format!(
                "expected Created, got {other:?}"
            )));
        }
    };
    // Duplicate ask with same client_request_id replays idempotently
    let ask_replay = store.create_attention_ask(
        &ask_params,
        Some("claude"),
        Some("claude::native_official"),
        AttentionAskMode::Bypass,
    )?;
    assert!(matches!(
        ask_replay,
        CreateAskOutcome::IdempotentReplay { .. }
    ));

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
            command_override: None,
            exit_plan_action: None,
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
        command_override: None,
        exit_plan_action: None,
    };
    let outbox_id = match store
        .begin_attention_resolve(&resolve_params, NoteDeliveryMode::InlineWithResponse)?
    {
        BeginResolveOutcome::Accepted {
            item: awaiting,
            outbox_id,
            ..
        } => {
            assert_eq!(awaiting.status, AttentionStatus::AwaitingDelivery);
            assert_eq!(awaiting.delivery_state, AttentionDeliveryState::Queued);
            outbox_id
        }
        other => {
            return Err(DbError::NotFound(format!(
                "expected Accepted, got {other:?}"
            )));
        }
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
fn preview_migration_keeps_legacy_prompts_out_of_preview_and_model_input()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("previews.db");
    let thread_id = {
        let db = Store::open(&db_path)?;
        let ws = db.create_workspace("ws", "/tmp", WorkspaceMode::Calm, IsolationMode::ReadOnly)?;
        let chat = db.create_thread(&ws.id, None, "old chat", ws.mode)?;
        db.append_user_prompt(&chat.id, "assembled prompt with attachments")?;
        db.enqueue_thread_message(&chat.id, "queued prompt", &[], &[])?;
        chat.id
    };
    rusqlite::Connection::open(&db_path)?.execute_batch(
        "DROP TABLE thread_stage_summaries;
         ALTER TABLE messages DROP COLUMN preview_run_id;
         ALTER TABLE messages DROP COLUMN user_input;
         ALTER TABLE thread_message_queue DROP COLUMN user_input;",
    )?;
    for _ in 0..2 {
        let db = Store::open(&db_path)?;
        let rows = db.thread_previews(Some(std::slice::from_ref(&thread_id)))?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].last_user_message.is_none());
        assert!(rows[0].stage_summary.is_none());
        assert_eq!(
            db.list_messages(&thread_id)?[0].content_md,
            "assembled prompt with attachments"
        );
        assert!(
            db.list_queued_thread_messages(&thread_id)?[0]
                .user_input
                .is_none()
        );
    }
    Ok(())
}

#[test]
fn migrates_legacy_approvals_and_events_tables_seamlessly() -> Result<(), Box<dyn std::error::Error>>
{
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

    let old = store.get_thread("thr_1")?;
    assert_eq!(old.title_source, TitleSource::Manual);
    assert_eq!(old.title, "Legacy Thread");
    assert!(
        store
            .update_thread_title("thr_1", "Overwrite", TitleSource::Generated)?
            .is_none()
    );
    assert_eq!(store.get_thread("thr_1")?, old);
    let migrated = store.get_attention_item("appr_old")?;
    assert_eq!(migrated.kind, AttentionKind::HumanGate);
    assert_eq!(migrated.status, AttentionStatus::Pending);
    assert_eq!(migrated.workspace_id, "ws_1");
    assert_eq!(migrated.original_input, "Old prompt");

    // Verify global event (NULL run_id & thread_id) now succeeds on migrated events table!
    let seq = store.persist_push_event(None, None, None, &PushEvent::AttentionChanged(migrated))?;
    assert!(seq >= 2);
    Ok(())
}

#[test]
fn migrates_legacy_rules_memory_into_memory_items() -> Result<(), Box<dyn std::error::Error>> {
    use legato_protocol::{MemoryKind, MemoryListParams, MemoryScope, MemoryState};

    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("legacy_rules.db");
    {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, root_path TEXT NOT NULL UNIQUE, mode TEXT NOT NULL, default_isolation TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE projects (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE, git_remote TEXT, default_branch TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE threads (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, project_id TEXT, title TEXT NOT NULL, mode TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0, active_run_id TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE rules_memory (id TEXT PRIMARY KEY, scope TEXT NOT NULL, scope_id TEXT, category TEXT NOT NULL, title TEXT NOT NULL, content_md TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0, source_run_id TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             INSERT INTO workspaces VALUES ('ws_a', 'Alpha', '/tmp/alpha', 'engineering', 'direct_snapshot', 10, 10);
             INSERT INTO projects VALUES ('proj_a', 'ws_a', 'alpha', '/tmp/alpha', NULL, 'main', 11, 11);
             INSERT INTO threads VALUES ('thr_a', 'ws_a', 'proj_a', 'T1', 'engineering', 0, 0, NULL, 12, 12);
             INSERT INTO rules_memory VALUES ('r_glob', 'global', NULL, 'preference', 'Reply Chinese', '请用中文回复', 1, NULL, 100, 100);
             INSERT INTO rules_memory VALUES ('r_proj_instr', 'project', 'proj_a', 'instruction', 'Use pnpm', 'Always use pnpm instead of npm', 1, NULL, 101, 101);
             INSERT INTO rules_memory VALUES ('r_proj_null', 'project', NULL, 'fact', 'Port', 'Dev server runs on 4321', 0, NULL, 102, 102);
             INSERT INTO rules_memory VALUES ('r_thread', 'thread', 'thr_a', 'fact', 'Temp', 'Temporary thread note', 0, NULL, 103, 103);",
        )?;
    }

    let store = Store::open(&db_path)?;
    let tables = store.list_core_tables()?;
    assert!(!tables.iter().any(|t| t == "rules_memory"));
    assert!(tables.iter().any(|t| t == "memory_items"));
    assert!(tables.iter().any(|t| t == "memory_revisions"));

    let glob = store.get_memory_item("r_glob")?;
    assert_eq!(glob.scope, MemoryScope::Personal);
    assert_eq!(glob.workspace_id, None);
    assert_eq!(glob.kind, MemoryKind::Memory);
    assert_eq!(glob.state, MemoryState::Active);

    let instr = store.get_memory_item("r_proj_instr")?;
    assert_eq!(instr.scope, MemoryScope::Workspace);
    assert_eq!(instr.workspace_id.as_deref(), Some("ws_a"));
    assert_eq!(instr.kind, MemoryKind::Rule);
    assert_eq!(instr.state, MemoryState::Active);

    let proj_null = store.get_memory_item("r_proj_null")?;
    assert_eq!(proj_null.scope, MemoryScope::Workspace);
    assert_eq!(proj_null.workspace_id.as_deref(), Some("ws_a"));
    assert_eq!(proj_null.kind, MemoryKind::Memory);
    assert_eq!(proj_null.state, MemoryState::Active);

    let thr = store.get_memory_item("r_thread")?;
    assert_eq!(thr.state, MemoryState::Archived);

    let active_all = store.list_memory_items(&MemoryListParams::default())?;
    assert_eq!(active_all.len(), 3);
    Ok(())
}

#[test]
fn memory_isolation_undo_suggestions_and_fts_budget() -> DbResult<()> {
    use legato_protocol::{
        MemoryKind, MemoryResolveSuggestionParams, MemoryScope, MemorySource, MemoryState,
        MemoryStorage, MemoryUpsertParams,
    };

    let store = Store::open_in_memory()?;
    let ws_a = store.create_workspace(
        "Alpha",
        "/tmp/ws-alpha",
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let ws_b = store.create_workspace(
        "Beta",
        "/tmp/ws-beta",
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;

    // Personal rule + Workspace A rule + Workspace B rule
    let p_rule = store.upsert_memory_item(
        &MemoryUpsertParams {
            scope: MemoryScope::Personal,
            kind: MemoryKind::Rule,
            storage: Some(MemoryStorage::Local),
            content_md: "Always respond concisely in Chinese".to_owned(),
            ..Default::default()
        },
        "user",
    )?;
    let a_rule = store.upsert_memory_item(
        &MemoryUpsertParams {
            scope: MemoryScope::Workspace,
            workspace_id: Some(ws_a.id.clone()),
            kind: MemoryKind::Rule,
            storage: Some(MemoryStorage::Local),
            content_md: "Alpha uses pnpm, never npm".to_owned(),
            ..Default::default()
        },
        "user",
    )?;
    let _b_rule = store.upsert_memory_item(
        &MemoryUpsertParams {
            scope: MemoryScope::Workspace,
            workspace_id: Some(ws_b.id.clone()),
            kind: MemoryKind::Rule,
            storage: Some(MemoryStorage::Local),
            content_md: "Beta uses cargo nextest".to_owned(),
            ..Default::default()
        },
        "user",
    )?;

    // Workspace A sees Personal + Alpha ONLY
    let rules_a = store.list_active_rules_for_workspace(&ws_a.id, &[])?;
    assert_eq!(rules_a.len(), 2);
    assert!(rules_a.iter().any(|r| r.id == p_rule.id));
    assert!(rules_a.iter().any(|r| r.id == a_rule.id));
    assert!(!rules_a.iter().any(|r| r.content_md.contains("Beta")));

    // Workspace B sees Personal + Beta ONLY
    let rules_b = store.list_active_rules_for_workspace(&ws_b.id, &[])?;
    assert_eq!(rules_b.len(), 2);
    assert!(!rules_b.iter().any(|r| r.content_md.contains("Alpha")));

    // Edit -> Undo rolls back content; Delete -> Undo restores from Archive
    let edited = store.upsert_memory_item(
        &MemoryUpsertParams {
            id: Some(a_rule.id.clone()),
            scope: MemoryScope::Workspace,
            workspace_id: Some(ws_a.id.clone()),
            kind: MemoryKind::Rule,
            storage: Some(MemoryStorage::Local),
            content_md: "Alpha uses bun".to_owned(),
            ..Default::default()
        },
        "user",
    )?;
    assert_eq!(edited.rev, 2);
    assert_eq!(edited.content_md, "Alpha uses bun");

    let (rolled_back, restored) = store.undo_memory_item(&a_rule.id, "user")?;
    assert!(!restored);
    assert_eq!(rolled_back.content_md, "Alpha uses pnpm, never npm");

    let deleted = store
        .delete_memory_item(&a_rule.id, "user")?
        .ok_or_else(|| DbError::NotFound("deleted item".into()))?;
    assert_eq!(deleted.state, MemoryState::Archived);
    assert_eq!(
        store.list_active_rules_for_workspace(&ws_a.id, &[])?.len(),
        1
    );

    let (undeleted, restored_flag) = store.undo_memory_item(&a_rule.id, "user")?;
    assert!(restored_flag);
    assert_eq!(undeleted.state, MemoryState::Active);
    assert_eq!(
        store.list_active_rules_for_workspace(&ws_a.id, &[])?.len(),
        2
    );

    // Suggested memories NEVER enter active injection, cap at 3/run, dedup, and resolve cleanly
    let s1 = store
        .create_suggested_memory(
            MemoryScope::Workspace,
            Some(&ws_a.id),
            MemoryKind::Memory,
            "Test suite runs via cargo test -p legato-daemon",
            MemorySource::AgentSuggested {
                agent_id: "claude".to_owned(),
                run_id: "run_1".to_owned(),
                thread_id: "thr_1".to_owned(),
            },
            Some("run_1"),
        )?
        .ok_or_else(|| DbError::NotFound("suggested item".into()))?;
    assert_eq!(s1.state, MemoryState::Suggested);
    // Duplicate suggestion is ignored
    let dup = store.create_suggested_memory(
        MemoryScope::Workspace,
        Some(&ws_a.id),
        MemoryKind::Memory,
        "  test suite runs via cargo test -p legato-daemon  ",
        MemorySource::AgentSuggested {
            agent_id: "claude".to_owned(),
            run_id: "run_1".to_owned(),
            thread_id: "thr_1".to_owned(),
        },
        Some("run_1"),
    )?;
    assert!(dup.is_none());
    // Not returned as active candidate while Suggested
    let (before_accept, _) = store.query_active_memory_candidates(&ws_a.id, &[], "cargo test")?;
    assert!(before_accept.is_empty());

    // Accept suggestion -> becomes Active and immediately retrievable
    let accepted = store.resolve_memory_suggestion(&MemoryResolveSuggestionParams {
        id: s1.id.clone(),
        accept: true,
        scope: None,
        workspace_id: None,
        kind: None,
        storage: None,
        content_md: None,
        replace_memory_id: None,
    })?;
    assert_eq!(accepted.state, MemoryState::Active);

    // 55+ memories: relevant ones rank first and respect N<=8 and token budget
    for idx in 0..55 {
        store.upsert_memory_item(
            &MemoryUpsertParams {
                scope: MemoryScope::Workspace,
                workspace_id: Some(ws_a.id.clone()),
                kind: MemoryKind::Memory,
                storage: Some(MemoryStorage::Local),
                content_md: format!(
                    "Unrelated architecture note #{idx} about legacy billing tables and CSS themes"
                ),
                ..Default::default()
            },
            "user",
        )?;
    }
    let target_mem = store.upsert_memory_item(
        &MemoryUpsertParams {
            scope: MemoryScope::Workspace,
            workspace_id: Some(ws_a.id.clone()),
            kind: MemoryKind::Memory,
            storage: Some(MemoryStorage::Local),
            content_md: "前端打包命令使用 pnpm build，测试命令是 cargo test -p legato-daemon"
                .to_owned(),
            ..Default::default()
        },
        "user",
    )?;

    let rev_before = store.current_memory_rev()?;
    let (candidates, fts_scores) = store.query_active_memory_candidates(
        &ws_a.id,
        &[],
        "legato-daemon cargo test pnpm build",
    )?;
    assert!(candidates.len() >= 56);
    assert!(
        fts_scores.contains_key(&target_mem.id),
        "expected FTS5 match for target_mem"
    );

    // Usage recording must NOT bump memory_revisions seq
    store.record_memory_usage(std::slice::from_ref(&target_mem.id))?;
    assert_eq!(store.current_memory_rev()?, rev_before);
    let refreshed = store.get_memory_item(&target_mem.id)?;
    assert_eq!(refreshed.use_count, 1);
    assert!(refreshed.last_used_at.is_some());

    // New change after rev_before appears in list_memory_changes_since for ws_a only
    let added = store.upsert_memory_item(
        &MemoryUpsertParams {
            scope: MemoryScope::Workspace,
            workspace_id: Some(ws_a.id.clone()),
            kind: MemoryKind::Rule,
            storage: Some(MemoryStorage::Local),
            content_md: "Never run git push without confirmation".to_owned(),
            ..Default::default()
        },
        "user",
    )?;
    let deltas_a = store.list_memory_changes_since(&ws_a.id, rev_before)?;
    assert_eq!(deltas_a.len(), 1);
    assert_eq!(deltas_a[0].0.id, added.id);
    let deltas_b = store.list_memory_changes_since(&ws_b.id, rev_before)?;
    assert!(deltas_b.is_empty());

    Ok(())
}

#[tokio::test]
async fn concurrent_wal_read_pool_and_writers_have_zero_busy_errors() -> DbResult<()> {
    let dir = tempfile::tempdir().map_err(|e| DbError::Invalid(e.to_string()))?;
    let db_path = dir.path().join("concurrent_wal.sqlite3");
    let store = Store::open(&db_path)?;
    assert!(store.read_pool_size() >= 4);

    let ws = store.create_workspace(
        "Concurrent",
        "/tmp/concurrent",
        WorkspaceMode::Engineering,
        IsolationMode::DirectSnapshot,
    )?;
    let thread = store.create_thread(&ws.id, None, "WAL Stress", WorkspaceMode::Engineering)?;

    let mut tasks = Vec::new();
    for w in 0..8 {
        let st = store.clone();
        let tid = thread.id.clone();
        tasks.push(tokio::spawn(async move {
            for i in 0..10 {
                let msg = format!("writer-{w}-msg-{i}");
                let tid2 = tid.clone();
                st.run_write(move |s| {
                    s.append_message(&tid2, None, None, MessageRole::User, None, &msg)?;
                    Ok(())
                })
                .await?;
            }
            DbResult::Ok(())
        }));
    }
    for _ in 0..16 {
        let st = store.clone();
        let tid = thread.id.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..15 {
                let tid2 = tid.clone();
                let _ = st.run_read(move |s| s.list_messages(&tid2)).await?;
            }
            DbResult::Ok(())
        }));
    }
    for t in tasks {
        t.await.map_err(|e| DbError::Join(e.to_string()))??;
    }
    let all = store.list_messages(&thread.id)?;
    assert_eq!(all.len(), 80);
    Ok(())
}

#[test]
fn scoped_bindings_ledgers_rooms_leases_artifacts_and_queue_work_end_to_end() -> DbResult<()> {
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "FlowWS",
        "/tmp/flow-ws",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(&ws.id, None, "Flow Thread", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Compare,
        IsolationMode::WorktreeCow,
        "Compare two designs",
        Some("claude"),
        None,
    )?;
    let node = store.create_run_node(
        &run.id,
        "cand_a",
        NodeKind::Agent,
        "Claude",
        Some("claude"),
        None,
        &[],
        None,
    )?;

    // G6: scoped native bindings never clobber main binding.
    store.upsert_scoped_native_binding(
        &thread.id,
        legato_protocol::BindingScopeKind::Main,
        "",
        "claude",
        "sid-main-1",
        "/tmp/flow-ws",
        1,
        r#"{"slot_key":"claude::native_official"}"#,
    )?;
    store.upsert_scoped_native_binding(
        &thread.id,
        legato_protocol::BindingScopeKind::Compare,
        &node.id,
        "claude",
        "sid-compare-branch",
        "/tmp/wt-cand-a",
        1,
        "{}",
    )?;
    store.upsert_scoped_native_binding(
        &thread.id,
        legato_protocol::BindingScopeKind::Discuss,
        "room-1",
        "claude",
        "sid-discuss-1",
        "/tmp/flow-ws",
        1,
        "{}",
    )?;
    let main_binding = store.get_scoped_native_binding(
        &thread.id,
        legato_protocol::BindingScopeKind::Main,
        "",
        "claude",
    )?;
    assert_eq!(
        main_binding.as_ref().map(|(s, _, r)| (s.as_str(), *r)),
        Some(("sid-main-1", 1))
    );
    let cmp_binding = store.get_scoped_native_binding(
        &thread.id,
        legato_protocol::BindingScopeKind::Compare,
        &node.id,
        "claude",
    )?;
    assert_eq!(
        cmp_binding.as_ref().map(|(s, _, _)| s.as_str()),
        Some("sid-compare-branch")
    );

    // Layer 1: ThreadLedger versioning & rollback truncation.
    let l1 = store.insert_thread_ledger(&legato_protocol::ThreadLedger {
        thread_id: thread.id.clone(),
        rev: 0,
        parent_rev: None,
        source_run_id: Some(run.id.clone()),
        source_shape: Some(RunShape::Single),
        goal_md: "Refactor auth middleware".to_owned(),
        acceptance_criteria: vec![],
        blocked_reason: None,
        decisions: vec![],
        constraints: vec![],
        verified_anchors: vec![],
        changes_digest: vec!["auth.rs (+10/-2)".to_owned()],
        open_questions: vec![],
        workspace_fingerprint: None,
        created_at: 0,
    })?;
    assert_eq!(l1.rev, 1);
    let mut l2 = l1.clone();
    l2.rev = 0;
    l2.parent_rev = Some(1);
    l2.goal_md = "Updated goal".to_owned();
    let l2 = store.insert_thread_ledger(&l2)?;
    assert_eq!(l2.rev, 2);
    assert_eq!(store.truncate_thread_ledgers_after_rev(&thread.id, 1)?, 1);
    assert_eq!(
        store.get_latest_thread_ledger(&thread.id)?.map(|l| l.rev),
        Some(1)
    );

    // Discussion rooms + messages + restart reconciliation.
    let room = store.create_discussion_room(
        &thread.id,
        &run.id,
        "claude",
        &["claude".to_owned(), "codex".to_owned()],
        "Architecture trade-off",
        None,
        Some(&run.id),
    )?;
    let rmsg = store.append_room_message(
        &room.id,
        legato_protocol::RoomSenderKind::Participant,
        Some("codex"),
        None,
        &["src/lib.rs:42".to_owned()],
        legato_protocol::RoomReactionKind::Rebuttal,
        "Mutex lock held across await",
    )?;
    assert_eq!(rmsg.seq, 1);
    let reconciled_rooms = store.reconcile_interrupted_discussions()?;
    assert_eq!(reconciled_rooms.len(), 1);
    assert_eq!(
        reconciled_rooms[0].status,
        legato_protocol::DiscussionRoomStatus::AwaitingDecision
    );

    // Worktree leases + NodeArtifact + Thread Queue + Bilingual FTS5 tags + Auto settings.
    let lease = store.create_worktree_lease(
        &thread.id,
        &run.id,
        Some(&node.id),
        "/tmp/flow-ws",
        "/tmp/nonexistent-wt",
        Some("abc1234"),
        None,
    )?;
    let reconciled_leases = store.reconcile_interrupted_worktree_leases()?;
    assert_eq!(reconciled_leases.len(), 1);
    assert_eq!(reconciled_leases[0].id, lease.id);
    assert_eq!(
        reconciled_leases[0].status,
        legato_protocol::WorktreeLeaseStatus::Cleaned
    );

    let art = store.create_node_artifact(
        &run.id,
        &node.id,
        "cand_a",
        1,
        legato_protocol::NodeVerdict::Pass,
        "Implemented clean retry",
        None,
        Some("deadbeef"),
        &["src/lib.rs".to_owned()],
        "ok",
        "",
        Some(0),
        None,
    )?;
    assert_eq!(
        store
            .latest_node_artifact_by_key(&run.id, "cand_a")?
            .map(|a| a.id),
        Some(art.id)
    );

    let qm = store.enqueue_thread_message(&thread.id, "Follow-up task", &[], &[])?;
    assert_eq!(store.list_queued_thread_messages(&thread.id)?.len(), 1);
    let popped = store.pop_next_queued_thread_message(&thread.id)?;
    assert_eq!(popped.map(|m| m.id), Some(qm.id));
    assert!(store.list_queued_thread_messages(&thread.id)?.is_empty());

    // Bilingual tags FTS5 match: Chinese content + English tag recalled by English query.
    let tagged = store.upsert_memory_item(
        &legato_protocol::MemoryUpsertParams {
            scope: legato_protocol::MemoryScope::Workspace,
            workspace_id: Some(ws.id.clone()),
            kind: legato_protocol::MemoryKind::Memory,
            content_md: "构建前必须清理缓存目录".to_owned(),
            tags: Some(vec!["cache".to_owned(), "build".to_owned()]),
            ..Default::default()
        },
        "user",
    )?;
    let (_, fts) = store.query_active_memory_candidates(&ws.id, &[], "cache build")?;
    assert!(fts.contains_key(&tagged.id));

    let settings = store.get_memory_auto_settings()?;
    assert!(settings.auto_extract_enabled);
    assert!(!settings.strict_confirm_all);
    let mut updated_settings = settings;
    updated_settings.strict_confirm_all = true;
    store.set_memory_auto_settings(&updated_settings)?;
    assert!(store.get_memory_auto_settings()?.strict_confirm_all);

    Ok(())
}

#[test]
fn migrates_legacy_native_bindings_and_memory_items_online() -> DbResult<()> {
    let dir = tempfile::tempdir().map_err(|e| DbError::Invalid(e.to_string()))?;
    let db_path = dir.path().join("legacy_v2_pre_flow.sqlite3");
    {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE workspaces (
                id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, root_path TEXT NOT NULL UNIQUE,
                mode TEXT NOT NULL DEFAULT 'calm', default_isolation TEXT NOT NULL DEFAULT 'direct_snapshot',
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             CREATE TABLE threads (
                id TEXT PRIMARY KEY NOT NULL, workspace_id TEXT NOT NULL, project_id TEXT,
                title TEXT NOT NULL, mode TEXT NOT NULL DEFAULT 'calm', pinned INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0, active_run_id TEXT,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             CREATE TABLE native_bindings (
                id TEXT PRIMARY KEY NOT NULL, thread_id TEXT NOT NULL, agent_id TEXT NOT NULL,
                native_session_id TEXT NOT NULL, cwd TEXT NOT NULL, metadata_json TEXT NOT NULL DEFAULT '{}',
                last_used_at INTEGER NOT NULL, UNIQUE(thread_id, agent_id)
             );
             CREATE TABLE memory_items (
                id TEXT PRIMARY KEY NOT NULL, scope TEXT NOT NULL, workspace_id TEXT,
                kind TEXT NOT NULL, storage TEXT NOT NULL DEFAULT 'local', state TEXT NOT NULL DEFAULT 'active',
                content_md TEXT NOT NULL, source_json TEXT NOT NULL DEFAULT '{\"kind\":\"manual\"}',
                last_used_at INTEGER, use_count INTEGER NOT NULL DEFAULT 0, rev INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
             );
             CREATE VIRTUAL TABLE memory_items_fts USING fts5(
                memory_id UNINDEXED, scope UNINDEXED, workspace_id UNINDEXED, content_md, tokenize = 'unicode61'
             );
             INSERT INTO workspaces VALUES ('ws-1', 'Legacy', '/tmp/legacy', 'engineering', 'direct_snapshot', 1, 1);
             INSERT INTO threads VALUES ('thr-1', 'ws-1', NULL, 'Old', 'engineering', 0, 0, NULL, 1, 1);
             INSERT INTO native_bindings VALUES ('b-1', 'thr-1', 'claude', 'sid-legacy', '/tmp/legacy', '{}', 100);
             INSERT INTO memory_items VALUES ('m-1', 'personal', NULL, 'memory', 'local', 'active', 'Keep replies short', '{\"kind\":\"manual\"}', NULL, 0, 1, 10, 10);",
        )?;
    }

    let store = Store::open(&db_path)?;
    // Legacy binding preserved as Main scope, and a Compare binding can coexist without conflict.
    assert_eq!(
        store.get_native_session_id("thr-1", "claude")?,
        Some("sid-legacy".to_owned())
    );
    store.upsert_scoped_native_binding(
        "thr-1",
        legato_protocol::BindingScopeKind::Compare,
        "node-1",
        "claude",
        "sid-compare",
        "/tmp/wt",
        1,
        "{}",
    )?;
    assert_eq!(
        store.get_native_session_id("thr-1", "claude")?,
        Some("sid-legacy".to_owned())
    );
    // Legacy memory item preserved with default new columns and searchable.
    let mem = store.get_memory_item("m-1")?;
    assert_eq!(mem.content_md, "Keep replies short");
    assert_eq!(
        mem.freshness_state,
        legato_protocol::MemoryFreshnessState::Fresh
    );
    Ok(())
}

#[test]
fn only_one_concurrent_prompt_claims_the_first_user_message()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("threads.db");
    let store = Store::open(&path)?;
    let ws =
        store.create_workspace("test", "root", WorkspaceMode::Calm, IsolationMode::ReadOnly)?;
    let thread = store.create_thread_with_source(
        &ws.id,
        None,
        "Initial",
        ws.mode,
        TitleSource::Placeholder,
    )?;
    store.append_message(&thread.id, None, None, MessageRole::System, None, "Ignored")?;
    // Separate writer connections exercise SQLite transaction boundaries as well
    // as the per-Store lock. The two prompts may share a millisecond timestamp.
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let writers = [store.clone(), Store::open(&path)?].map(|db| {
        let id = thread.id.clone();
        let ready = barrier.clone();
        std::thread::spawn(move || {
            ready.wait();
            db.append_user_prompt(&id, "Concurrent")
        })
    });
    let mut first_count = 0;
    for writer in writers {
        let (_, first) = writer.join().map_err(|_| "writer panicked")??;
        first_count += usize::from(first);
    }
    assert_eq!(first_count, 1);
    assert_eq!(store.list_messages(&thread.id)?.len(), 3);
    let after_restart = Store::open(&path)?;
    assert!(!after_restart.append_user_prompt(&thread.id, "again")?.1);
    Ok(())
}

#[test]
fn generated_titles_only_replace_placeholders_and_do_not_reorder_threads() -> DbResult<()> {
    let store = Store::open_in_memory()?;
    let ws =
        store.create_workspace("test", "root", WorkspaceMode::Calm, IsolationMode::ReadOnly)?;
    let thread = store.create_thread_with_source(
        &ws.id,
        None,
        "Initial",
        ws.mode,
        TitleSource::Placeholder,
    )?;
    let saved = store.update_thread_title(&thread.id, "Generated", TitleSource::Generated)?;
    let saved = saved.ok_or_else(|| DbError::NotFound("missing thread".into()))?;
    assert_eq!(saved.updated_at, thread.updated_at);
    assert_eq!(saved.title_source, TitleSource::Generated);
    assert_eq!(saved.title, "Generated");
    assert!(
        store
            .update_thread_title(&thread.id, "Again", TitleSource::Generated)?
            .is_none()
    );
    store.update_thread_title(&thread.id, "Manual", TitleSource::Manual)?;
    assert!(
        store
            .update_thread_title(&thread.id, "Too late", TitleSource::Generated)?
            .is_none()
    );
    assert_eq!(store.get_thread(&thread.id)?.title, "Manual");
    assert_eq!(
        store.list_threads(Some(&ws.id), false)?[0].title_source,
        TitleSource::Manual
    );
    Ok(())
}

#[test]
fn wave2_context_receipts_custom_acp_seen_and_queue_reorder() -> DbResult<()> {
    let store = Store::open_in_memory()?;
    let ws = store.create_workspace(
        "wave2",
        "/tmp/wave2",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(&ws.id, None, "W2 Thread", ws.mode)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        "test",
        Some("claude"),
        None,
    )?;

    // 1. Context receipts persistence & lookup
    let saved_rec = store.save_context_receipt(NewContextReceipt {
        run_id: run.id.clone(),
        node_id: None,
        thread_id: thread.id.clone(),
        agent_id: "claude".to_owned(),
        mode: "cross_agent_packet".to_owned(),
        included_count: 5,
        total_count: 7,
        truncated_count: 2,
        prompt_tokens_est: 840,
        injected_markdown: "# Context Spine\n- Rule 1".to_owned(),
        activated_skills: vec!["rust-review".to_owned()],
        prioritized_mcps: vec!["postgres".to_owned()],
    })?;
    let fetched = store
        .get_latest_context_receipt(&thread.id, Some(&run.id))?
        .ok_or_else(|| DbError::NotFound("receipt".into()))?;
    assert_eq!(fetched.id, saved_rec.id);
    assert_eq!(fetched.included_count, 5);
    assert_eq!(fetched.truncated_count, 2);
    assert_eq!(fetched.activated_skills, vec!["rust-review"]);
    assert_eq!(fetched.prioritized_mcps, vec!["postgres"]);

    // 2. Custom ACP harness CRUD + built-in name conflict protection
    let mut env = std::collections::BTreeMap::new();
    env.insert("FOO".to_owned(), "bar".to_owned());
    let custom = store.upsert_custom_acp_harness(&legato_protocol::CustomAcpUpsertParams {
        id: None,
        display_name: "Goose ACP".to_owned(),
        binary: "goose".to_owned(),
        args: vec!["acp".to_owned()],
        env,
        default_model: Some("goose-default".to_owned()),
        models: vec!["goose-default".to_owned()],
        reads_agents_md_natively: true,
        enabled: true,
    })?;
    assert_eq!(custom.id, "acp-goose-acp");
    assert_eq!(store.list_custom_acp_harnesses()?.len(), 1);
    assert!(
        store
            .upsert_custom_acp_harness(&legato_protocol::CustomAcpUpsertParams {
                id: Some("claude".to_owned()),
                display_name: "Conflict".to_owned(),
                binary: "claude".to_owned(),
                args: Vec::new(),
                env: std::collections::BTreeMap::new(),
                default_model: None,
                models: Vec::new(),
                reads_agents_md_natively: false,
                enabled: true,
            })
            .is_err()
    );
    assert!(store.delete_custom_acp_harness(&custom.id)?);
    assert!(store.list_custom_acp_harnesses()?.is_empty());

    // 3. Queue reorder persistence
    let q1 = store.enqueue_thread_message(&thread.id, "first", &[], &[])?;
    let q2 = store.enqueue_thread_message(&thread.id, "second", &[], &[])?;
    let q3 = store.enqueue_thread_message(&thread.id, "third", &[], &[])?;
    let reordered =
        store.reorder_thread_queue(&thread.id, &[q3.id.clone(), q1.id.clone(), q2.id.clone()])?;
    let prompts: Vec<&str> = reordered.iter().map(|m| m.prompt.as_str()).collect();
    assert_eq!(prompts, vec!["third", "first", "second"]);

    // 4. Attention seen_at + telemetry metadata
    let attn = store.create_attention_item(NewAttentionItem {
        kind: AttentionKind::Permission,
        workspace_id: ws.id.clone(),
        workspace_name: ws.name.clone(),
        thread_id: thread.id.clone(),
        thread_title: thread.title.clone(),
        run_id: Some(run.id.clone()),
        node_id: None,
        agent_id: Some("claude".to_owned()),
        slot_key: None,
        slot_label: None,
        group_key: None,
        title: "Run cargo test".to_owned(),
        question: "Allow command?".to_owned(),
        consequence: "Runs tests".to_owned(),
        evidence_json: "{}".to_owned(),
        options: Vec::new(),
        original_input: "run tests".to_owned(),
        summary: None,
        summary_state: AttentionSummaryState::None,
        resolver_ref: None,
    })?;
    assert_eq!(attn.seen_at, None);
    assert_eq!(
        attn.axis_state,
        Some(legato_protocol::AttentionAxisState::InputRequired)
    );
    assert_eq!(
        store.mark_attention_seen(std::slice::from_ref(&attn.id))?,
        1
    );
    let updated = store.update_attention_telemetry(
        &attn.id,
        Some(legato_protocol::AttentionAxisState::LimitReached),
        Some(15_400),
        Some(4),
    )?;
    assert!(updated.seen_at.is_some());
    assert_eq!(
        updated.axis_state,
        Some(legato_protocol::AttentionAxisState::LimitReached)
    );
    assert_eq!(updated.run_duration_ms, Some(15_400));
    assert_eq!(updated.tool_calls_count, Some(4));
    Ok(())
}

#[test]
fn wave3_budget_subruns_goals_schema_quarantine_and_rolling_backups()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("legato.sqlite3");

    // Re-open 5 times -> rolling backup ring keeps at most 3 pre-open backups.
    let mut store = Store::open(&db_path)?;
    for _ in 0..5 {
        drop(store);
        std::thread::sleep(std::time::Duration::from_millis(5));
        store = Store::open(&db_path)?;
    }
    let backups: Vec<_> = std::fs::read_dir(dir.path().join("backups"))?
        .flatten()
        .collect();
    assert!(
        !backups.is_empty() && backups.len() <= 3,
        "rolling backup ring must retain 1..=3 snapshots, got {}",
        backups.len()
    );

    let ws = store.create_workspace(
        "W3",
        "/tmp/legato-w3",
        WorkspaceMode::Engineering,
        IsolationMode::WorktreeCow,
    )?;
    let thread = store.create_thread(&ws.id, None, "Wave 3 Thread", WorkspaceMode::Engineering)?;
    let run = store.create_run(
        &thread.id,
        RunShape::Single,
        IsolationMode::WorktreeCow,
        "Run W3",
        Some("claude"),
        None,
    )?;

    // 1. Two-tier budget policies + usage + override
    let pol = store.upsert_budget_policy(&legato_protocol::BudgetUpsertParams {
        id: None,
        scope: legato_protocol::BudgetScope::Global,
        scope_id: None,
        label: "Monthly API Cap".to_owned(),
        billing_kind: legato_protocol::BillingKind::MeteredApi,
        monthly_limit_cents: 1000,
        soft_warn_pct: 80,
        hard_stop_pct: 100,
        enabled: true,
    })?;
    store.record_budget_usage(
        Some(&ws.id),
        Some("prov_1"),
        Some(&run.id),
        legato_protocol::BillingKind::MeteredApi,
        850,
        12_000,
    )?;
    store.record_budget_usage(
        Some(&ws.id),
        None,
        Some(&run.id),
        legato_protocol::BillingKind::SubscriptionIncluded,
        0,
        45_000,
    )?;
    assert_eq!(
        store.sum_monthly_metered_cents(legato_protocol::BudgetScope::Global, None)?,
        850
    );
    assert_eq!(store.sum_monthly_subscription_tokens()?, 45_000);
    let inc = store.record_budget_incident(
        &pol.id,
        Some(&run.id),
        Some(&thread.id),
        legato_protocol::BudgetSeverity::HardStop,
        1050,
        1000,
    )?;
    let overridden = store.override_budget_incident(&inc.id, 500)?;
    assert!(overridden.is_some_and(|i| i.resolved && i.override_cents == 500));
    assert!(store.list_active_budget_incidents()?.is_empty());

    // 2. Sub-runs & plan comments & frozen workflow defs
    let sub = legato_protocol::SubRunDelegateRecord {
        id: "sub_1".to_owned(),
        parent_run_id: run.id.clone(),
        thread_id: thread.id.clone(),
        agent_id: "codex".to_owned(),
        model: Some("gpt-5.4".to_owned()),
        mode: legato_protocol::SubRunDelegateMode::Review,
        prompt: "Audit auth diff".to_owned(),
        depth: 1,
        permission_ceiling: legato_protocol::PermissionMode::ReadOnly,
        risk_tier: Some(legato_protocol::PermissionRiskTier::ReadOnly),
        status: legato_protocol::SubRunDelegateStatus::Running,
        output_preview: "Inspecting...".to_owned(),
        error: None,
        created_at: 100,
        updated_at: 100,
    };
    store.upsert_sub_run(&sub)?;
    assert_eq!(store.list_sub_runs(Some(&run.id), None)?.len(), 1);
    let cmt = store.add_plan_comment(&run.id, "plan", 12, "Slice 2", "Add rate-limit test")?;
    assert_eq!(store.list_plan_comments(&run.id, None)?, vec![cmt]);
    store.save_workflow_frozen_def(&run.id, "name: test\nnodes: []\n", "abcd1234")?;
    assert_eq!(store.increment_workflow_rework(&run.id)?, 1);
    store.set_workflow_borrowed_for_chat(&run.id, true, Some("implement"))?;
    let frozen = store.get_workflow_frozen_def(&run.id)?;
    assert!(frozen.is_some_and(|f| f.borrowed_for_chat && f.rework_count == 1));

    // 3. Session Goals
    let goal = store.upsert_session_goal(&legato_protocol::ThreadGoalSetParams {
        thread_id: thread.id.clone(),
        goal_md: "Make all auth tests pass".to_owned(),
        acceptance_criteria: None,
        max_turns: 6,
        max_tokens: 100_000,
        silence_check_secs: 45,
    })?;
    assert_eq!(goal.status, legato_protocol::SessionGoalStatus::Active);
    assert_eq!(store.list_active_session_goals()?.len(), 1);
    assert!(store.stop_session_goal(&thread.id)?);
    assert!(store.list_active_session_goals()?.is_empty());

    // 4. MCP tool schema-drift quarantine
    let s1 = store.record_mcp_tool_schema(
        "srv_gh",
        "create_issue",
        "hash_v1_abcdef012345",
        legato_protocol::ToolRiskClass::Write,
    )?;
    assert!(!s1.quarantined);
    let s2 = store.record_mcp_tool_schema(
        "srv_gh",
        "create_issue",
        "hash_v2_999999999999",
        legato_protocol::ToolRiskClass::Write,
    )?;
    assert!(s2.quarantined, "schema mutation must auto-quarantine tool");
    let approved = store.approve_mcp_tool_quarantine("srv_gh", "create_issue")?;
    assert!(approved.is_some_and(|a| !a.quarantined && a.approved_hash == "hash_v2_999999999999"));
    Ok(())
}

#[test]
fn legacy_mcp_fingerprints_are_not_catalog_entries_on_reopen() -> DbResult<()> {
    use legato_protocol::ToolRiskClass;
    let dir = tempfile::tempdir().map_err(|e| DbError::Invalid(e.to_string()))?;
    let path = dir.path().join("legacy-mcp.sqlite3");
    rusqlite::Connection::open(&path)?.execute_batch(
        "CREATE TABLE mcp_tool_schemas (
            server_id TEXT NOT NULL, tool_name TEXT NOT NULL, approved_hash TEXT NOT NULL,
            latest_hash TEXT NOT NULL, risk_class TEXT NOT NULL, quarantined INTEGER NOT NULL,
            quarantine_reason TEXT, updated_at INTEGER NOT NULL, PRIMARY KEY(server_id, tool_name));
         INSERT INTO mcp_tool_schemas VALUES ('srv','send','abc','def','write',1,'drift',1);",
    )?;
    for _ in 0..2 {
        let store = Store::open(&path)?;
        let record = store
            .get_mcp_tool_schema("srv", "send")?
            .ok_or_else(|| DbError::NotFound("send".into()))?;
        assert_eq!(record.approved_hash, "abc");
        assert_eq!(record.latest_hash, "def");
        assert!(record.quarantined);
        assert_eq!(record.quarantine_reason.as_deref(), Some("drift"));
        store.record_mcp_tool_schema("srv", "list", "ghi", ToolRiskClass::Read)?;
        assert!(store.list_mcp_tool_schemas_for_server("srv")?.is_empty());
    }
    Store::open(&path)?.record_mcp_tool_schema_with_catalog(
        "srv",
        "send",
        "def",
        ToolRiskClass::Write,
        Some("Send"),
        Some("{}"),
    )?;
    let catalog = Store::open(&path)?.list_mcp_tool_schemas_for_server("srv")?;
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].input_schema_json, "{}");
    assert_eq!(catalog[0].approved_hash, "abc");
    assert!(catalog[0].quarantined);
    Ok(())
}

#[test]
fn policy_rule_origin_cannot_be_reassigned_or_deleted_via_another_interface() -> DbResult<()> {
    use legato_protocol::{
        PolicyEffect, PolicyOrigin, PolicyScope, PolicyTarget, PolicyUpsertParams,
    };
    let store = Store::open_in_memory()?;
    let mut rule = PolicyUpsertParams {
        id: Some("grant".into()),
        name: "cargo test".into(),
        effect: PolicyEffect::Allow,
        scope: PolicyScope::Session {
            thread_id: "thread".into(),
        },
        origin: PolicyOrigin::SessionAllowSimilar,
        target: PolicyTarget::CommandExec {
            command_pattern: "cargo test".into(),
            cwd_glob: Some("/repo".into()),
            harness_id: Some("claude".into()),
        },
        enabled: true,
        reason: None,
    };
    let grant = store.upsert_policy_rule(&rule)?;
    rule.origin = PolicyOrigin::UserConfigured;
    assert!(matches!(
        store.upsert_policy_rule(&rule),
        Err(DbError::Conflict(_))
    ));
    assert!(!store.delete_policy_rule(&grant.id)?);
    assert_eq!(store.list_session_grants("thread")?, vec![grant]);
    assert!(store.revoke_session_grant("grant")?);
    store.upsert_policy_rule(&rule)?;
    assert!(!store.revoke_session_grant("grant")?);
    assert!(store.delete_policy_rule("grant")?);
    Ok(())
}
