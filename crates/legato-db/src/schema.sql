-- Legato v2 Clean-Slate Schema: 26 strongly-typed core tables + FTS5 message & memory indexes.
-- Requires SQLite WAL mode and PRAGMA foreign_keys = ON.

-- 1. Workspaces (top-level Calm Studio or Engineering ADE space)
CREATE TABLE IF NOT EXISTS workspaces (
    id                TEXT PRIMARY KEY NOT NULL,
    name              TEXT NOT NULL,
    root_path         TEXT NOT NULL UNIQUE,
    mode              TEXT NOT NULL DEFAULT 'calm',
    default_isolation TEXT NOT NULL DEFAULT 'direct_snapshot',
    merge_verify_enabled INTEGER,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);

-- 2. Projects (Git repositories or scoped folders inside a workspace)
CREATE TABLE IF NOT EXISTS projects (
    id             TEXT PRIMARY KEY NOT NULL,
    workspace_id   TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    path           TEXT NOT NULL UNIQUE,
    git_remote     TEXT,
    default_branch TEXT,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_projects_workspace ON projects(workspace_id);

-- 3. Threads (the primary user-facing conversation and task container)
CREATE TABLE IF NOT EXISTS threads (
    id            TEXT PRIMARY KEY NOT NULL,
    workspace_id  TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id    TEXT REFERENCES projects(id) ON DELETE SET NULL,
    title         TEXT NOT NULL,
    title_source  TEXT NOT NULL DEFAULT 'manual',
    mode          TEXT NOT NULL DEFAULT 'calm',
    pinned           INTEGER NOT NULL DEFAULT 0,
    archived         INTEGER NOT NULL DEFAULT 0,
    active_run_id    TEXT,
    active_run_epoch INTEGER NOT NULL DEFAULT 0,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_threads_workspace_updated ON threads(workspace_id, updated_at DESC);

-- 4. Runs (polymorphic execution: single | discuss | compare | dag)
CREATE TABLE IF NOT EXISTS runs (
    id               TEXT PRIMARY KEY NOT NULL,
    thread_id        TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    shape            TEXT NOT NULL,
    status           TEXT NOT NULL,
    run_epoch        INTEGER NOT NULL DEFAULT 1,
    waiting_reason_json TEXT,
    isolation_mode   TEXT NOT NULL,
    prompt           TEXT NOT NULL,
    primary_agent_id TEXT,
    workflow_def_id  TEXT,
    base_snapshot_id TEXT,
    resume_context_json TEXT,
    resume_checkpoint_json TEXT,
    summary_md       TEXT,
    error_code       TEXT,
    error_detail     TEXT,
    started_at       INTEGER,
    finished_at      INTEGER,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_runs_thread_created ON runs(thread_id, created_at DESC);

-- 5. Run Nodes (individual agent, command, or gate nodes within a Run)
CREATE TABLE IF NOT EXISTS run_nodes (
    id            TEXT PRIMARY KEY NOT NULL,
    run_id        TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_key      TEXT NOT NULL,
    kind          TEXT NOT NULL,
    label         TEXT NOT NULL,
    agent_id      TEXT,
    model         TEXT,
    status        TEXT NOT NULL,
    attempt_epoch INTEGER NOT NULL DEFAULT 1,
    retry_count   INTEGER NOT NULL DEFAULT 0,
    attempt_count INTEGER NOT NULL DEFAULT 0,
    last_retry_feedback TEXT,
    deps_json     TEXT NOT NULL DEFAULT '[]',
    worktree_path TEXT,
    native_session_id TEXT,
    native_session_slot_key TEXT,
    native_session_cwd TEXT,
    input_text    TEXT,
    output_md     TEXT NOT NULL DEFAULT '',
    exit_code     INTEGER,
    tokens_in     INTEGER NOT NULL DEFAULT 0,
    tokens_out    INTEGER NOT NULL DEFAULT 0,
    cost_usd      REAL NOT NULL DEFAULT 0.0,
    error_code    TEXT,
    started_at    INTEGER,
    finished_at   INTEGER,
    UNIQUE(run_id, node_key)
);
CREATE INDEX IF NOT EXISTS idx_run_nodes_run ON run_nodes(run_id);

-- Only interruption and its claim transfer a live native session across epochs.
-- A retry or failover can be interrupted before its new adapter even starts.
CREATE TRIGGER IF NOT EXISTS run_nodes_reset_native_session
AFTER UPDATE OF attempt_epoch ON run_nodes
WHEN NEW.attempt_epoch <> OLD.attempt_epoch AND OLD.native_session_id IS NOT NULL
     AND NEW.status <> 'interrupted'
     AND NOT (OLD.status = 'interrupted' AND NEW.status = 'pending')
BEGIN
    UPDATE run_nodes SET native_session_id = NULL, native_session_slot_key = NULL,
                         native_session_cwd = NULL WHERE id = NEW.id;
END;

-- 6. Messages + FTS5 full-text search index
-- Only the latest generated stage is retained. Never bump the sidebar sort key.
CREATE TABLE IF NOT EXISTS run_boards (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    last_event_seq INTEGER NOT NULL,
    snapshot_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS thread_stage_summaries (
    thread_id TEXT PRIMARY KEY NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    run_id TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    summary TEXT NOT NULL,
    is_final INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS messages (
    latest_live_input TEXT,
    preview_run_id TEXT REFERENCES runs(id) ON DELETE SET NULL,
    user_input TEXT,
    id         TEXT PRIMARY KEY NOT NULL,
    thread_id  TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    run_id     TEXT REFERENCES runs(id) ON DELETE SET NULL,
    node_id    TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    role       TEXT NOT NULL,
    agent_id   TEXT,
    content_md TEXT NOT NULL,
    tag        TEXT,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_messages_thread_created ON messages(thread_id, created_at ASC);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    message_id UNINDEXED,
    thread_id UNINDEXED,
    content_md,
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO messages_fts(message_id, thread_id, content_md)
    VALUES (new.id, new.thread_id, new.content_md);
END;

CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
    DELETE FROM messages_fts WHERE message_id = old.id;
END;

CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF content_md ON messages BEGIN
    DELETE FROM messages_fts WHERE message_id = old.id;
    INSERT INTO messages_fts(message_id, thread_id, content_md)
    VALUES (new.id, new.thread_id, new.content_md);
END;

-- 7. Events (append-only audit & durable push-event replay log)
CREATE TABLE IF NOT EXISTS events (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id       TEXT REFERENCES runs(id) ON DELETE CASCADE,
    node_id      TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    thread_id    TEXT REFERENCES threads(id) ON DELETE CASCADE,
    event_type   TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_events_run_seq ON events(run_id, seq ASC);
CREATE INDEX IF NOT EXISTS idx_events_type_seq ON events(event_type, seq ASC);

-- 8. Snapshots (workspace rollback checkpoints before/after runs)
CREATE TABLE IF NOT EXISTS snapshots (
    id                 TEXT PRIMARY KEY NOT NULL,
    thread_id          TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    run_id             TEXT REFERENCES runs(id) ON DELETE SET NULL,
    kind               TEXT NOT NULL,
    git_head           TEXT,
    tree_manifest_json TEXT NOT NULL,
    created_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_snapshots_thread ON snapshots(thread_id, created_at DESC);

-- 9. Blob Store (content-addressed SHA-256 blobs for diffs, snapshots, artifacts)
CREATE TABLE IF NOT EXISTS blob_store (
    hash       TEXT PRIMARY KEY NOT NULL,
    size_bytes INTEGER NOT NULL,
    content    BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    code_only  INTEGER NOT NULL DEFAULT 0 CHECK(code_only IN (0, 1))
);

-- 10. Patches (first-class Patch & Verify deliverable)
CREATE TABLE IF NOT EXISTS patches (
    id                  TEXT PRIMARY KEY NOT NULL,
    run_id              TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_id             TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    thread_id           TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    title               TEXT NOT NULL,
    summary             TEXT NOT NULL,
    base_ref            TEXT,
    target_branch       TEXT,
    worktree_path       TEXT,
    diff_blob_hash      TEXT NOT NULL REFERENCES blob_store(hash),
    files_changed_json  TEXT NOT NULL DEFAULT '[]',
    verification_status TEXT NOT NULL DEFAULT 'pending',
    verification_log    TEXT,
    apply_status        TEXT NOT NULL DEFAULT 'draft',
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_patches_thread ON patches(thread_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_patches_run ON patches(run_id);
CREATE INDEX IF NOT EXISTS idx_patches_blob ON patches(diff_blob_hash);

-- 11. Review Comments (inline file/line comments on a Patch)
CREATE TABLE IF NOT EXISTS review_comments (
    id          TEXT PRIMARY KEY NOT NULL,
    patch_id    TEXT NOT NULL REFERENCES patches(id) ON DELETE CASCADE,
    file_path   TEXT NOT NULL,
    line_number INTEGER NOT NULL,
    author      TEXT NOT NULL,
    body        TEXT NOT NULL,
    resolved    INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_review_comments_patch ON review_comments(patch_id);

-- 12. Attention Items (global Attention Bus: actionable approvals/questions + activity feed)
CREATE TABLE IF NOT EXISTS attention_items (
    id                     TEXT PRIMARY KEY NOT NULL,
    kind                   TEXT NOT NULL,
    blocking               INTEGER NOT NULL DEFAULT 1,
    status                 TEXT NOT NULL DEFAULT 'pending',
    version                INTEGER NOT NULL DEFAULT 1,
    workspace_id           TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    workspace_name         TEXT NOT NULL DEFAULT '',
    thread_id              TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    thread_title           TEXT NOT NULL DEFAULT '',
    run_id                 TEXT REFERENCES runs(id) ON DELETE CASCADE,
    node_id                TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    agent_id               TEXT,
    slot_key               TEXT,
    slot_label             TEXT,
    group_key              TEXT,
    title                  TEXT NOT NULL,
    question               TEXT NOT NULL DEFAULT '',
    consequence            TEXT NOT NULL DEFAULT '',
    evidence_json          TEXT NOT NULL DEFAULT '{}',
    options_json           TEXT NOT NULL DEFAULT '[]',
    original_input         TEXT NOT NULL DEFAULT '',
    summary_json           TEXT,
    summary_state          TEXT NOT NULL DEFAULT 'none',
    summary_error          TEXT,
    decision_json          TEXT,
    decided_by             TEXT,
    delivery_state         TEXT NOT NULL DEFAULT 'none',
    delivery_error         TEXT,
    resolver_ref           TEXT,
    expire_reason          TEXT,
    last_client_request_id TEXT,
    read_at                INTEGER,
    seen_at                INTEGER,
    axis_state             TEXT,
    run_duration_ms        INTEGER,
    tool_calls_count       INTEGER,
    created_at             INTEGER NOT NULL,
    updated_at             INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_attention_items_lane_status ON attention_items(blocking, status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_attention_items_workspace ON attention_items(workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_attention_items_thread ON attention_items(thread_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_attention_items_run ON attention_items(run_id);

-- 13. Attention Messages (follow-up ask Q&A history on an attention item)
CREATE TABLE IF NOT EXISTS attention_messages (
    id                 TEXT PRIMARY KEY NOT NULL,
    item_id            TEXT NOT NULL REFERENCES attention_items(id) ON DELETE CASCADE,
    question           TEXT NOT NULL,
    responder_agent_id TEXT,
    responder_slot_key TEXT,
    mode               TEXT NOT NULL,
    status             TEXT NOT NULL DEFAULT 'queued',
    answer_md          TEXT,
    bypass_run_id      TEXT,
    client_request_id  TEXT,
    created_at         INTEGER NOT NULL,
    answered_at        INTEGER
);
CREATE INDEX IF NOT EXISTS idx_attention_messages_item ON attention_messages(item_id, created_at ASC);
CREATE UNIQUE INDEX IF NOT EXISTS idx_attention_messages_idemp
    ON attention_messages(item_id, client_request_id)
    WHERE client_request_id IS NOT NULL;

-- 14. Attention Outbox (durable decision delivery queue with idempotent client_request_id)
CREATE TABLE IF NOT EXISTS attention_outbox (
    id                TEXT PRIMARY KEY NOT NULL,
    item_id           TEXT NOT NULL REFERENCES attention_items(id) ON DELETE CASCADE,
    item_version      INTEGER NOT NULL,
    client_request_id TEXT NOT NULL UNIQUE,
    payload_json      TEXT NOT NULL,
    status            TEXT NOT NULL DEFAULT 'pending',
    attempts          INTEGER NOT NULL DEFAULT 0,
    last_error        TEXT,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    delivered_at      INTEGER
);
CREATE INDEX IF NOT EXISTS idx_attention_outbox_status ON attention_outbox(status, created_at ASC);

-- 15. Memory Items (Personal / Workspace × Rule / Memory with path/glob scope, anchors, freshness, tags & FTS5)
CREATE TABLE IF NOT EXISTS memory_items (
    id                   TEXT PRIMARY KEY NOT NULL,
    scope                TEXT NOT NULL,
    workspace_id         TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    kind                 TEXT NOT NULL,
    storage              TEXT NOT NULL DEFAULT 'local',
    state                TEXT NOT NULL DEFAULT 'active',
    content_md           TEXT NOT NULL,
    source_json          TEXT NOT NULL DEFAULT '{"kind":"manual"}',
    category             TEXT NOT NULL DEFAULT 'general',
    path_globs_json      TEXT NOT NULL DEFAULT '[]',
    anchor_files_json    TEXT NOT NULL DEFAULT '[]',
    freshness_state      TEXT NOT NULL DEFAULT 'fresh',
    auto_mode            TEXT NOT NULL DEFAULT 'manual',
    confidence           REAL,
    supersedes_memory_id TEXT,
    tags_text            TEXT NOT NULL DEFAULT '',
    last_used_at         INTEGER,
    use_count            INTEGER NOT NULL DEFAULT 0,
    rev                  INTEGER NOT NULL DEFAULT 1,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_memory_items_scope_ws_state
    ON memory_items(scope, workspace_id, state, kind, updated_at DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS memory_items_fts USING fts5(
    memory_id UNINDEXED,
    scope UNINDEXED,
    workspace_id UNINDEXED,
    content_md,
    tags_text,
    tokenize = 'unicode61'
);

CREATE TRIGGER IF NOT EXISTS memory_items_ai AFTER INSERT ON memory_items BEGIN
    INSERT INTO memory_items_fts(memory_id, scope, workspace_id, content_md, tags_text)
    VALUES (new.id, new.scope, COALESCE(new.workspace_id, ''), new.content_md, COALESCE(new.tags_text, ''));
END;

CREATE TRIGGER IF NOT EXISTS memory_items_ad AFTER DELETE ON memory_items BEGIN
    DELETE FROM memory_items_fts WHERE memory_id = old.id;
END;

CREATE TRIGGER IF NOT EXISTS memory_items_au AFTER UPDATE OF content_md, tags_text, scope, workspace_id ON memory_items BEGIN
    DELETE FROM memory_items_fts WHERE memory_id = old.id;
    INSERT INTO memory_items_fts(memory_id, scope, workspace_id, content_md, tags_text)
    VALUES (new.id, new.scope, COALESCE(new.workspace_id, ''), new.content_md, COALESCE(new.tags_text, ''));
END;

-- 16. Memory Revisions (ordered revision log for real Undo, rollback, and hot-resume delta tracking)
CREATE TABLE IF NOT EXISTS memory_revisions (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    memory_id  TEXT NOT NULL REFERENCES memory_items(id) ON DELETE CASCADE,
    rev        INTEGER NOT NULL,
    content_md TEXT NOT NULL,
    state      TEXT NOT NULL,
    changed_by TEXT NOT NULL DEFAULT 'user',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_memory_revisions_item ON memory_revisions(memory_id, seq DESC);

-- 17. Native Bindings (scoped per thread x scope_kind x scope_id x agent_id so branches never clobber main)
CREATE TABLE IF NOT EXISTS native_bindings (
    id                TEXT PRIMARY KEY NOT NULL,
    thread_id         TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    scope_kind        TEXT NOT NULL DEFAULT 'main',
    scope_id          TEXT NOT NULL DEFAULT '',
    agent_id          TEXT NOT NULL,
    native_session_id TEXT NOT NULL,
    cwd               TEXT NOT NULL,
    ledger_rev        INTEGER NOT NULL DEFAULT 0,
    metadata_json     TEXT NOT NULL DEFAULT '{}',
    last_used_at      INTEGER NOT NULL,
    UNIQUE(thread_id, scope_kind, scope_id, agent_id)
);
CREATE INDEX IF NOT EXISTS idx_native_bindings_thread_scope
    ON native_bindings(thread_id, scope_kind, scope_id);

-- 15. Workflow Definitions (declarative YAML DAGs with optional cron schedules)
CREATE TABLE IF NOT EXISTS workflow_defs (
    id               TEXT PRIMARY KEY NOT NULL,
    workspace_id     TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    description      TEXT NOT NULL DEFAULT '',
    yaml_source      TEXT NOT NULL,
    schedule_cron     TEXT,
    schedule_enabled  INTEGER NOT NULL DEFAULT 0,
    next_run_at       INTEGER,
    last_fingerprint  TEXT,
    skip_if_unchanged INTEGER NOT NULL DEFAULT 1,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_workflow_defs_workspace ON workflow_defs(workspace_id);

-- 16. MCP Audit Logs (full invocation & approval audit trail for MCP Hub tool calls)
CREATE TABLE IF NOT EXISTS mcp_audit_logs (
    id                TEXT PRIMARY KEY NOT NULL,
    server_id         TEXT NOT NULL,
    server_name       TEXT NOT NULL,
    tool_name         TEXT NOT NULL,
    namespaced_name   TEXT NOT NULL,
    workspace_id      TEXT,
    thread_id         TEXT,
    run_id            TEXT,
    node_id           TEXT,
    agent_id          TEXT,
    approval_policy   TEXT NOT NULL,
    approval_outcome  TEXT NOT NULL,
    idempotency_key   TEXT,
    attention_item_id TEXT,
    arguments_json    TEXT NOT NULL DEFAULT '{}',
    is_error          INTEGER NOT NULL DEFAULT 0,
    error_message     TEXT,
    duration_ms       INTEGER NOT NULL DEFAULT 0,
    created_at        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_mcp_audit_server_created ON mcp_audit_logs(server_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_mcp_audit_workspace_created ON mcp_audit_logs(workspace_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_mcp_audit_run_created ON mcp_audit_logs(run_id, created_at DESC);

-- Audit identities survive removal of the originating session, as do MCP audit logs.
CREATE TABLE IF NOT EXISTS code_executions (
    id            TEXT PRIMARY KEY NOT NULL,
    request_hash  TEXT NOT NULL UNIQUE,
    workspace_id  TEXT NOT NULL,
    thread_id     TEXT NOT NULL,
    run_id        TEXT NOT NULL,
    node_id       TEXT NOT NULL,
    attempt_epoch INTEGER NOT NULL,
    script_hash   TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'running',
    calls         INTEGER NOT NULL DEFAULT 0,
    bytes         INTEGER NOT NULL DEFAULT 0,
    truncated     INTEGER NOT NULL DEFAULT 0 CHECK(truncated IN (0, 1)),
    started_at    INTEGER NOT NULL,
    finished_at   INTEGER,
    CHECK((status = 'running') = (finished_at IS NULL))
);
CREATE INDEX IF NOT EXISTS idx_code_executions_run ON code_executions(run_id, node_id, attempt_epoch);

CREATE TABLE IF NOT EXISTS code_calls (
    execution_id TEXT NOT NULL REFERENCES code_executions(id),
    ordinal      INTEGER NOT NULL,
    audit_id     TEXT NOT NULL UNIQUE REFERENCES mcp_audit_logs(id),
    args_hash    TEXT NOT NULL,
    schema_hash  TEXT NOT NULL,
    PRIMARY KEY(execution_id, ordinal)
);

-- Keep only page receipts after the underlying payload expires.
CREATE TABLE IF NOT EXISTS code_artifact_reads (
    execution_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    artifact_id TEXT NOT NULL,
    byte_offset INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    FOREIGN KEY(execution_id, ordinal) REFERENCES code_calls(execution_id, ordinal)
);
CREATE INDEX IF NOT EXISTS idx_code_artifact_reads_call ON code_artifact_reads(execution_id,ordinal);

-- Resolve the entire attempt in one statement, including ownership and cancellation.
CREATE VIEW IF NOT EXISTS code_attempts AS
SELECT t.workspace_id, t.id AS thread_id, r.id AS run_id, n.id AS node_id, n.attempt_epoch,
       r.status IN ('running','waiting_approval') AND
       n.status IN ('running','waiting_approval') AS active
FROM run_nodes n JOIN runs r ON r.id=n.run_id JOIN threads t ON t.id=r.thread_id
WHERE n.status NOT IN ('cancelled','interrupted') AND r.status NOT IN ('cancelled','interrupted');

CREATE TABLE IF NOT EXISTS code_artifacts (
    id           TEXT PRIMARY KEY NOT NULL,
    execution_id TEXT NOT NULL REFERENCES code_executions(id),
    workspace_id TEXT NOT NULL,
    node_id      TEXT NOT NULL REFERENCES run_nodes(id) ON DELETE CASCADE,
    blob_hash    TEXT NOT NULL REFERENCES blob_store(hash),
    size_bytes   INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_code_artifacts_workspace ON code_artifacts(workspace_id, execution_id, size_bytes);
CREATE INDEX IF NOT EXISTS idx_code_artifacts_node ON code_artifacts(node_id);
CREATE INDEX IF NOT EXISTS idx_code_artifacts_expiry ON code_artifacts(expires_at);
CREATE INDEX IF NOT EXISTS idx_code_artifacts_blob ON code_artifacts(blob_hash);

-- Covers both expiry and session deletion. Ordinary blob writers permanently clear
-- code_only, including for snapshot manifests and recovery data held in JSON.
CREATE TRIGGER IF NOT EXISTS code_artifacts_release_blob AFTER DELETE ON code_artifacts
BEGIN
    DELETE FROM blob_store WHERE hash=OLD.blob_hash AND code_only=1
        AND NOT EXISTS (SELECT 1 FROM code_artifacts WHERE blob_hash=OLD.blob_hash)
        AND NOT EXISTS (SELECT 1 FROM patches WHERE diff_blob_hash=OLD.blob_hash);
END;

-- 20. Thread Ledgers (Layer 1 versioned working memory with Git Fork/FF/Merge/Rollback semantics)
CREATE TABLE IF NOT EXISTS thread_ledgers (
    thread_id                TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    rev                      INTEGER NOT NULL,
    parent_rev               INTEGER,
    source_run_id            TEXT,
    source_shape             TEXT,
    goal_md                  TEXT NOT NULL DEFAULT '',
    decisions_json           TEXT NOT NULL DEFAULT '[]',
    constraints_json         TEXT NOT NULL DEFAULT '[]',
    verified_anchors_json    TEXT NOT NULL DEFAULT '[]',
    changes_digest_json      TEXT NOT NULL DEFAULT '[]',
    open_questions_json      TEXT NOT NULL DEFAULT '[]',
    acceptance_criteria_json TEXT NOT NULL DEFAULT '[]',
    blocked_reason           TEXT,
    workspace_fingerprint_json TEXT,
    created_at               INTEGER NOT NULL,
    PRIMARY KEY (thread_id, rev)
);
CREATE INDEX IF NOT EXISTS idx_thread_ledgers_thread_rev ON thread_ledgers(thread_id, rev DESC);

-- Coalesce unpublished goal/run status changes per thread. Rollback discards stale revisions.
CREATE TABLE IF NOT EXISTS pending_ledger_updates (
    thread_id TEXT PRIMARY KEY,
    rev INTEGER NOT NULL,
    FOREIGN KEY (thread_id, rev) REFERENCES thread_ledgers(thread_id, rev) ON DELETE CASCADE
);

-- 21. Discussion Rooms (Shared Room Bus + Claims Board + DecisionPacket persistence)
CREATE TABLE IF NOT EXISTS discussion_rooms (
    id                    TEXT PRIMARY KEY NOT NULL,
    thread_id             TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    run_id                TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    moderator_agent_id    TEXT NOT NULL,
    participants_json     TEXT NOT NULL DEFAULT '[]',
    topic                 TEXT NOT NULL,
    source_patch_id       TEXT,
    parked_compare_run_id TEXT,
    claims_board_json     TEXT NOT NULL DEFAULT '{"entries":[]}',
    decision_packet_json  TEXT,
    status                TEXT NOT NULL DEFAULT 'running',
    round_count           INTEGER NOT NULL DEFAULT 0,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_discussion_rooms_thread ON discussion_rooms(thread_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_discussion_rooms_run ON discussion_rooms(run_id);

-- 22. Room Messages (ordered event-sourced utterances inside a Discussion Room)
CREATE TABLE IF NOT EXISTS room_messages (
    id                 TEXT PRIMARY KEY NOT NULL,
    room_id            TEXT NOT NULL REFERENCES discussion_rooms(id) ON DELETE CASCADE,
    seq                INTEGER NOT NULL,
    sender_kind        TEXT NOT NULL,
    agent_id           TEXT,
    reply_to_msg_id    TEXT,
    evidence_refs_json TEXT NOT NULL DEFAULT '[]',
    reaction_kind      TEXT NOT NULL,
    content_md         TEXT NOT NULL,
    created_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_room_messages_room_seq ON room_messages(room_id, seq ASC);

-- 23. Worktree Leases (isolated Compare / Fusion / Workflow worktree lifecycle & restart reconciliation)
CREATE TABLE IF NOT EXISTS worktree_leases (
    id               TEXT PRIMARY KEY NOT NULL,
    thread_id        TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    run_id           TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_id          TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    repo_root        TEXT NOT NULL,
    worktree_path    TEXT NOT NULL,
    base_ref         TEXT,
    base_snapshot_id TEXT,
    status           TEXT NOT NULL DEFAULT 'running',
    lease_epoch      INTEGER NOT NULL DEFAULT 1,
    verify_status    TEXT NOT NULL DEFAULT 'pending',
    verify_command   TEXT,
    verify_log       TEXT,
    strategy_summary TEXT,
    created_at       INTEGER NOT NULL,
    updated_at       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_worktree_leases_thread ON worktree_leases(thread_id, updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_worktree_leases_run ON worktree_leases(run_id);

-- 24. Node Artifacts (typed upstream -> downstream Workflow DAG artifacts & resume checkpoints)
CREATE TABLE IF NOT EXISTS node_artifacts (
    id                  TEXT PRIMARY KEY NOT NULL,
    run_id              TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_id             TEXT NOT NULL REFERENCES run_nodes(id) ON DELETE CASCADE,
    node_key            TEXT NOT NULL,
    attempt             INTEGER NOT NULL DEFAULT 1,
    verdict             TEXT NOT NULL DEFAULT 'pass',
    summary_md          TEXT NOT NULL DEFAULT '',
    patch_id            TEXT,
    worktree_commit_sha TEXT,
    changed_files_json  TEXT NOT NULL DEFAULT '[]',
    stdout_tail         TEXT NOT NULL DEFAULT '',
    stderr_tail         TEXT NOT NULL DEFAULT '',
    exit_code           INTEGER,
    structured_json     TEXT,
    created_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_node_artifacts_run ON node_artifacts(run_id, created_at ASC);

-- 25. Thread Message Queue (Enter silent queue while Single is running, D7)
CREATE TABLE IF NOT EXISTS thread_message_queue (
    board_enabled INTEGER NOT NULL DEFAULT 0,
    drawing_options_json TEXT,
    user_input TEXT,
    id              TEXT PRIMARY KEY NOT NULL,
    thread_id       TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    prompt          TEXT NOT NULL,
    agents_json     TEXT NOT NULL DEFAULT '[]',
    references_json TEXT NOT NULL DEFAULT '[]',
    status          TEXT NOT NULL DEFAULT 'queued',
    sort_order      INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_thread_queue_thread ON thread_message_queue(thread_id, sort_order ASC, created_at ASC);

-- 26. Memory Auto Settings (global singleton row id = 1 for D14 background extraction & Dreaming)
CREATE TABLE IF NOT EXISTS memory_auto_settings (
    id                   INTEGER PRIMARY KEY CHECK (id = 1),
    auto_extract_enabled INTEGER NOT NULL DEFAULT 1,
    strict_confirm_all   INTEGER NOT NULL DEFAULT 0,
    claude_native_mode   TEXT NOT NULL DEFAULT 'coexist_dedup',
    dreaming_enabled     INTEGER NOT NULL DEFAULT 1,
    updated_at           INTEGER NOT NULL
);

-- 27. Auditable Context Receipts (full injected markdown + included/total/truncated counts)
CREATE TABLE IF NOT EXISTS context_receipts (
    id                    TEXT PRIMARY KEY NOT NULL,
    run_id                TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_id               TEXT REFERENCES run_nodes(id) ON DELETE SET NULL,
    thread_id             TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    agent_id              TEXT NOT NULL,
    mode                  TEXT NOT NULL,
    included_count        INTEGER NOT NULL DEFAULT 0,
    total_count           INTEGER NOT NULL DEFAULT 0,
    truncated_count       INTEGER NOT NULL DEFAULT 0,
    prompt_tokens_est     INTEGER NOT NULL DEFAULT 0,
    injected_markdown     TEXT NOT NULL DEFAULT '',
    activated_skills_json TEXT NOT NULL DEFAULT '[]',
    prioritized_mcps_json TEXT NOT NULL DEFAULT '[]',
    created_at            INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_context_receipts_thread ON context_receipts(thread_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_context_receipts_run ON context_receipts(run_id, created_at DESC);

-- 28. Custom ACP CLI Harnesses (user-registered generic ACP binaries)
CREATE TABLE IF NOT EXISTS custom_acp_harnesses (
    id                       TEXT PRIMARY KEY NOT NULL,
    display_name             TEXT NOT NULL,
    binary                   TEXT NOT NULL,
    args_json                TEXT NOT NULL DEFAULT '[]',
    env_json                 TEXT NOT NULL DEFAULT '[]',
    default_model            TEXT,
    models_json              TEXT NOT NULL DEFAULT '[]',
    reads_agents_md_natively INTEGER NOT NULL DEFAULT 0,
    enabled                  INTEGER NOT NULL DEFAULT 1,
    created_at               INTEGER NOT NULL,
    updated_at               INTEGER NOT NULL
);

-- 29. Two-Tier Budget Policies (separates subscription_included telemetry from metered_api hard stops)
CREATE TABLE IF NOT EXISTS budget_policies (
    id                  TEXT PRIMARY KEY NOT NULL,
    scope               TEXT NOT NULL DEFAULT 'global',
    scope_id            TEXT,
    label               TEXT NOT NULL,
    billing_kind        TEXT NOT NULL DEFAULT 'metered_api',
    monthly_limit_cents INTEGER NOT NULL DEFAULT 5000,
    soft_warn_pct       INTEGER NOT NULL DEFAULT 80,
    hard_stop_pct       INTEGER NOT NULL DEFAULT 100,
    enabled             INTEGER NOT NULL DEFAULT 1,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL
);

-- 30. Budget Incidents & Spend Telemetry (80% soft warn / 100% hard stop with human override)
CREATE TABLE IF NOT EXISTS budget_incidents (
    id             TEXT PRIMARY KEY NOT NULL,
    policy_id      TEXT NOT NULL REFERENCES budget_policies(id) ON DELETE CASCADE,
    run_id         TEXT,
    thread_id      TEXT,
    severity       TEXT NOT NULL,
    spent_cents    INTEGER NOT NULL DEFAULT 0,
    limit_cents    INTEGER NOT NULL DEFAULT 0,
    override_cents INTEGER NOT NULL DEFAULT 0,
    resolved       INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_budget_incidents_policy ON budget_incidents(policy_id, created_at DESC);

CREATE TABLE IF NOT EXISTS budget_usage_ledger (
    id           TEXT PRIMARY KEY NOT NULL,
    policy_scope TEXT NOT NULL DEFAULT 'global',
    workspace_id TEXT,
    provider_id  TEXT,
    run_id       TEXT,
    billing_kind TEXT NOT NULL DEFAULT 'metered_api',
    cost_cents   INTEGER NOT NULL DEFAULT 0,
    tokens_total INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_budget_usage_created ON budget_usage_ledger(created_at DESC);

-- 31. In-Turn Cross-Harness Sub-Runs (`legato_delegate`)
CREATE TABLE IF NOT EXISTS sub_runs (
    id                 TEXT PRIMARY KEY NOT NULL,
    parent_run_id      TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    thread_id          TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    agent_id           TEXT NOT NULL,
    model              TEXT,
    mode               TEXT NOT NULL DEFAULT 'review',
    prompt             TEXT NOT NULL,
    depth              INTEGER NOT NULL DEFAULT 1,
    permission_ceiling TEXT NOT NULL DEFAULT 'read_only',
    risk_tier          TEXT,
    status             TEXT NOT NULL DEFAULT 'queued',
    output_preview     TEXT NOT NULL DEFAULT '',
    error              TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sub_runs_parent ON sub_runs(parent_run_id, created_at ASC);
CREATE INDEX IF NOT EXISTS idx_sub_runs_thread ON sub_runs(thread_id, updated_at DESC);

-- 32. Bounded Autonomous Session Goals (45s silence patrol via SmallModel)
CREATE TABLE IF NOT EXISTS session_goals (
    id                 TEXT PRIMARY KEY NOT NULL,
    thread_id          TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    goal_md            TEXT NOT NULL,
    max_turns          INTEGER NOT NULL DEFAULT 8,
    turns_used         INTEGER NOT NULL DEFAULT 0,
    max_tokens         INTEGER NOT NULL DEFAULT 250000,
    tokens_used        INTEGER NOT NULL DEFAULT 0,
    silence_check_secs INTEGER NOT NULL DEFAULT 45,
    status             TEXT NOT NULL DEFAULT 'active',
    last_verdict       TEXT,
    last_checked_at    INTEGER,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_session_goals_thread ON session_goals(thread_id, updated_at DESC);

-- 33. Markdown Plan Inline Review Comments (RPI workflow)
CREATE TABLE IF NOT EXISTS plan_comments (
    id         TEXT PRIMARY KEY NOT NULL,
    run_id     TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    node_id    TEXT NOT NULL,
    line       INTEGER NOT NULL DEFAULT 1,
    quote      TEXT NOT NULL DEFAULT '',
    comment    TEXT NOT NULL,
    resolved   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_plan_comments_run ON plan_comments(run_id, created_at ASC);

-- 34. MCP Tool Schema Fingerprints & Cached Catalog (Rug-Pull Quarantine + Progressive Discovery)
CREATE TABLE IF NOT EXISTS mcp_tool_schemas (
    server_id           TEXT NOT NULL,
    tool_name           TEXT NOT NULL,
    approved_hash       TEXT NOT NULL,
    latest_hash         TEXT NOT NULL,
    risk_class          TEXT NOT NULL DEFAULT 'read',
    quarantined         INTEGER NOT NULL DEFAULT 0,
    quarantine_reason   TEXT,
    description         TEXT NOT NULL DEFAULT '',
    input_schema_json   TEXT NOT NULL DEFAULT '',
    updated_at          INTEGER NOT NULL,
    PRIMARY KEY (server_id, tool_name)
);

-- 35. Frozen Workflow Definitions per Run (immutable snapshot + rework counter)
CREATE TABLE IF NOT EXISTS workflow_frozen_defs (
    run_id             TEXT PRIMARY KEY NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    yaml_source        TEXT NOT NULL,
    frozen_fingerprint TEXT NOT NULL,
    rework_count       INTEGER NOT NULL DEFAULT 0,
    borrowed_for_chat  INTEGER NOT NULL DEFAULT 0,
    paused_node_key    TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL
);

-- 36. Per-Workspace × Context (workspace | worktree) × Harness Native Permission Defaults
CREATE TABLE IF NOT EXISTS workspace_harness_permissions (
    workspace_id      TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    context_kind      TEXT NOT NULL DEFAULT 'workspace',
    agent_id          TEXT NOT NULL,
    selection_json    TEXT NOT NULL,
    smart_risk_assist INTEGER NOT NULL DEFAULT 1,
    updated_at        INTEGER NOT NULL,
    PRIMARY KEY (workspace_id, context_kind, agent_id)
);
CREATE INDEX IF NOT EXISTS idx_ws_harness_perms_ws
    ON workspace_harness_permissions(workspace_id, context_kind);

-- 37. Declarative Hard Guardrail Policy Rules (physically separated from soft memory_items)
CREATE TABLE IF NOT EXISTS policy_rules (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    effect      TEXT NOT NULL,
    scope_kind  TEXT NOT NULL,
    scope_id    TEXT NOT NULL DEFAULT '',
    origin      TEXT NOT NULL,
    target_json TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 1,
    reason      TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_policy_rules_scope ON policy_rules(scope_kind, scope_id, enabled);

-- 38. Per-Workspace Policy Settings (e.g. strict Workflow high-risk bypass blocking)
CREATE TABLE IF NOT EXISTS workspace_policy_settings (
    workspace_id           TEXT PRIMARY KEY NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    strict_workflow_safety INTEGER NOT NULL DEFAULT 0,
    updated_at             INTEGER NOT NULL
);

-- Immutable attribution survives local rollback and node replacement.
CREATE TABLE IF NOT EXISTS external_side_effects (
    idempotency_key TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT,
    thread_id TEXT,
    run_id TEXT,
    node_id TEXT,
    attempt_epoch INTEGER NOT NULL,
    op TEXT NOT NULL,
    call_seq INTEGER NOT NULL CHECK(call_seq > 0),
    request_hash TEXT UNIQUE,
    summary TEXT NOT NULL,
    is_write INTEGER NOT NULL CHECK(is_write IN (0, 1)),
    status TEXT NOT NULL CHECK(status IN ('pending','completed','failed','unknown')),
    created_at INTEGER NOT NULL,
    finished_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_effects_attempt
    ON external_side_effects(run_id, node_id, attempt_epoch, workspace_id, call_seq);
CREATE INDEX IF NOT EXISTS idx_effects_rollback
    ON external_side_effects(workspace_id, thread_id, created_at);
