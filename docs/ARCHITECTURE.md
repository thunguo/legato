# Legato v2 Architecture

## Repository Layout

Single Cargo workspace (`unsafe_code = "forbid"`, `clippy::unwrap_used = "deny"`, `clippy::dbg_macro = "deny"`, `clippy::unimplemented = "deny"`, zero `mod.rs`) + thin NSH frontend:

```text
legato/
├── Cargo.toml                         # Unified 8-crate workspace + strict lints
├── crates/
│   ├── legato-ts-derive/              # Proc-macro `#[derive(TsExport)]` for compile-time Rust -> TS generation
│   ├── legato-protocol/               # Domain models, ErrorCode, 3-node DAG YAML, JSON-RPC 2.0 + TS manifest (`ts_export/`)
│   ├── legato-client/                 # Lightweight UDS DaemonClient, hot-upgrade handshake, stdio MCP relay
│   ├── legato-db/                     # SQLite WAL + 4-reader pool (`pool.rs`, `tx.rs`) + 9 domain repos (`repo/`) + FTS5 + SHA-256 blob_store
│   ├── legato-gateway/                # Independent loopback AI gateway (`config.rs`, `secrets.rs`, `codecs/`, `resilience.rs`, `server/`)
│   ├── legato-daemon/                 # Resident async Tokio daemon (`legatod`) with strict 6-layer DAG:
│   │   ├── src/lib.rs                 # Minimal public lifecycle API + composition root binding `app` & `rpc`
│   │   ├── src/infra/                 # L0: error, event_bus, harness_specs, harness_permissions, policy, risk, budget, attention_bus, orchestration_store, runtime_contracts, memory_support, sandbox, small_model, workflows
│   │   ├── src/execution/             # L1: types, harness, protocol (claude/codex/acp/pi), engine (dispatch/agent_node/discussion/fusion/dag_gate/planner/followup/summary), ledger, context_spine, routing, catalog, isolation, git_ops, diff_hunks, auth_flow, pty, terminal
│   │   ├── src/services/              # L2: 8 domain facades (thread, workspace, patch, run, attention, memory/{extraction,dreaming,import_export}, intent, orchestration)
│   │   ├── src/capabilities/          # L3: unified Capability Hub — McpHub (`mcp/`) + SkillHub (`skill/`)
│   │   ├── src/app/                   # L4: DaemonState (`context.rs`), TaskTracker + cooperative memory worker + teardown (`lifecycle.rs`), unified UDS/WS `run_session_loop` (`transport.rs`)
│   │   ├── src/rpc/                   # L5: thin JSON-RPC 2.0 handlers split by domain (system, thread, run, patch_git, attention, memory+intent, orchestration, capabilities, policy)
│   │   ├── tests/architecture_layers.rs # Static guard: zero mod.rs, strict 6-layer DAG, CLI isolation, strict lints
│   │   ├── tests/concurrency_invariants.rs # Deterministic Rust concurrency invariants matching the 3 Quint specs
│   │   ├── tests/pbt_*.rs             # Property-based tests (`proptest`): Diff/AGENTS.md, AttentionBus/Risk, Gateway SSE, Workflow DAG, SQLite CAS
│   │   ├── tests/phase3_policy_workflow_mcp.rs # Phase 3 proptest + integration: L0 PolicyEvaluator, 2-layer workflow static safety, MCP progressive discovery
│   │   └── tests/integration/         # End-to-end integration & eval suites (core_runs, attention_inbox, memory_rules, patch_workflow, routing_gateway, lifecycle_perf, flow_foundation, four_shapes, memory_eval)
│   └── legato-cli/                    # Lightweight `legato` CLI (`daemon`, `status`, `ping`, `agents`, `threads`, `mcp`, `upgrade-stop`, `export-types`) — depends only on `legato-client` + `legato-protocol`
├── ext/legato-native/                 # Thin NSH desktop bridge (zero SQLite, zero polling, `init_lock`-serialized cold start & auto hot-upgrade)
├── ui/
│   ├── generated/protocol.ts          # Auto-generated from Rust (enforced in CI via `legato export-types --check`)
│   ├── design.ts                      # Locked 4px spacing grid, 5 font sizes, 3 weights, semantic `theme.json`
│   ├── i18n/                          # Built-in zh-CN & en-US dictionaries + ErrorCode translator + Longbridge sync
│   ├── transport/daemon.ts            # NativeDaemonTransport (UDS push) + WebSocketDaemonTransport
│   ├── stores/                        # Focused NSH context() stores + PushEventBatcher (32ms) + pure logic modules
│   └── *.tsx                          # Idiomatic nsh-longbridge views (Chat, Inbox, Memory, Providers, AutoRouting, Capabilities, Settings, Workbench)
├── docs/specs/                        # Executable Quint formal concurrency specs (`run_scheduler_handoff`, `compare_worktree_lease`, `attention_bus_outbox`)
├── scripts/
│   ├── check-specs.sh                 # Quint typecheck + 10,000-sample invariant verification gate (local + CI)
│   ├── check-ui.py                    # nsh-longbridge UI boundary & component registry audit
│   ├── setup-nsh.py                   # Safe NSH override setup (respects local `.cargo/config.toml`)
│   └── release-macos.sh               # macOS release build, hardened-runtime codesign, notarization & checksum
└── tests/                             # Node native tests: composer, dag, deltaBatcher, design_audit, fuse, i18n, inbox, pushReducer
```

## Zero-Polling Push & Hot-Upgrade Handshake

```text
NSH UI (Domain Stores + 32ms PushEventBatcher)
   │
   ├── Desktop: ext/legato-native (Daemon.call + async Daemon.nextEvent)
   │      ├── Auto handshake: `daemon.hello` -> if outdated & idle, auto `daemon.shutdown_for_upgrade` -> spawn fresh `legatod`
   │      └── Unix Domain Socket (multiplexed NDJSON RpcRequest / WireFrame via `legato-client`)
   │
   └── Remote / Mobile / Web: WebSocketDaemonTransport
          └── Authenticated WS (`Authorization: Bearer <token>` or `?token=...`)
                 │
                 ▼
          legatod (Tokio Async Runtime · Strict 6-Layer DAG)
            ├── L5 rpc/ -> L4 app/ (DaemonState + unified UDS/WS SessionLoop + TaskTracker)
            ├── L3 capabilities/ (McpHub + SkillHub + progressive disclosure + per-tool approvals)
            ├── L2 services/ (Thread / Workspace / Patch / Run / Attention / Memory / Intent / Orchestration)
            ├── L1 execution/ (RunEngine + Live Context Spine + Routing + 7-Harness Bridges + Isolation)
            ├── L0 infra/ (EventPublisher + AttentionBus + OrchestrationStore + HarnessSpec + SmallModel)
            └── SQLite WAL + 4-reader pool + FTS5 (`legato-db`) & loopback multi-protocol AI Gateway (`legato-gateway`)
```

## Core SQLite Tables (`legato-db`)

1. `workspaces` — Calm Studio / Engineering ADE roots
2. `projects` — Git repositories inside a workspace
3. `threads` — primary conversation & task container (with monotonic `active_run_epoch` CAS fence)
4. `runs` — polymorphic execution (`single | discuss | compare | dag`) with monotonic `run_epoch`, `waiting_reason_json`, `resume_context_json` and `resume_checkpoint_json`
5. `run_nodes` — `agent`, `command`, or `gate` nodes with per-candidate `worktree_path`, an `attempt_epoch` fence, scoped native session ID, slot and working directory, `retry_count`, `attempt_count` and `last_retry_feedback`
6. `messages` (+ `messages_fts` virtual index & triggers) — full-text + CJK searchable history
7. `events` — sequenced append-only run, handoff, and `events.replay` push log
8. `snapshots` — atomic pre/post-run rollback manifests
9. `blob_store` — SHA-256 content-addressed deduplicated blobs
10. `patches` — first-class `Patch & Verify` records
11. `review_comments` — inline file/line review threads
12. `attention_items` / `attention_messages` / `attention_outbox` — global inbox state machine, follow-up asks, idempotent durable delivery outbox
13. `memory_items` / `memory_revisions` (+ `memory_items_fts`) — workspace-isolated Personal & Workspace Rules / Memories with revision undo and `AGENTS.md` sync
14. `mcp_audit_logs` — per-invocation MCP tool audit & approval history
15. `native_bindings` — scoped `(thread_id × scope_kind × scope_id × agent_id)` native CLI session IDs + `ledger_rev` for `HotResume` & `Away-Delta` (branches never clobber `main`)
16. `workflow_defs` — saved declarative workflows with validated 5-field cron schedules
17. `thread_ledgers` — Layer 1 Git-style versioned per-thread working memory (`decisions`, `constraints`, `verified_anchors`, `workspace_fingerprint`, `acceptance_criteria_json`, `blocked_reason`)
18. `discussion_rooms` / `room_messages` — persisted shared-bus multi-Harness Discussion Rooms, Claims Board, and structured `DecisionPacket`
19. `worktree_leases` — dependency-ready Compare / Fusion / Workflow worktree lifecycle, `lease_epoch` CAS verify fence & restart reconciliation
20. `node_artifacts` — typed upstream → downstream Workflow DAG artifacts & resume checkpoints
21. `thread_message_queue` — silent `Enter` message queue while Single runs are active
22. `memory_auto_settings` — global settings for background `SmallModel` extraction, Dreaming, and native memory coexistence
23. `policy_rules` / `workspace_policy_settings` — declarative L0 hard guardrails (`Deny > Ask > Allow`, MCP arg conditions, PatchPath, CommandExec, structured `SessionAllowSimilar` grants) physically isolated from `memory_items`, plus workspace `strict_workflow_safety` elevation
24. `mcp_tool_schemas` — cached MCP tool definitions (descriptions + input schemas + SHA-256 drift hashes + quarantine flags) powering lazy upstream connection and progressive tool discovery (`mcp_search_tools` / `mcp_call_tool`)
25. `workflow_frozen_defs` — immutable run definition and fingerprint, chat loan, pause point and rework count
26. `external_side_effects` — operation status and idempotency key retained across local history edits, linked to `mcp_audit_logs.idempotency_key` for MCP calls
27. `pending_ledger_updates` — newest unpublished ledger revision per thread, with rollback cleanup by foreign key cascade

## Interruption and recovery

`daemon.shutdown_for_upgrade` closes run admission and waits up to 15 seconds for running work. At the deadline the daemon fences unfinished runs and nodes in one SQLite transaction, cancels workers and captures their final workspace state. Startup applies the same reconciliation before worktree garbage collection. Pending durable human gates keep their own resolver. A CLI approval loses its live responder and expires. Each interrupted Single, Compare or DAG run gets one activity notice per epoch. A specialized `run.fuse` worker retains its files and must be retried from the source comparison because a chat turn lacks the fusion inputs.

`run.resume` validates retained directories and snapshot ownership. It checks the frozen workflow fingerprint and current workspace policy, then claims the run and thread together. A chat loan, competing owner or stale epoch aborts the transaction. Only interrupted attempts return to pending. A native session can resume only in its original provider slot and directory. Partial diffs live in `blob_store`. The original worktrees remain authoritative. The DAG scheduler reads feedback and retry counters from the same nodes it resumed.

The existing L1 `ResourceGuardState` resizes global and per-workspace permits in place. `orchestration.set_concurrency_limits` persists both values in the orchestration store. Queued `run_updated` events carry a position and limit or a cooldown deadline. The L4 reconciler is tracked alongside Cron and session goals. It calls L2 `RunService` on permit release, run completion or hold expiry. Admission checks the run epoch and thread owner before waking the worker.

## Merge verification and rollback

Parallel branches are applied in deterministic order to an isolated staging tree. A conflict leaves the shared tree untouched and retains the branches. Compare adoption, joins and three-way merges use the project check with a 30-second cap unless `workspaces.merge_verify_enabled` disables it. Verification failure exposes logs, an explicit force decision and an AI repair path. Publication rechecks the target tree and policy under the repository write lock. Git checks the whole delta before applying it. Byte and permission backups support recovery from reported write failures. This does not guarantee filesystem atomicity across power loss.

Legato records MCP writes, Git pushes and Forge mutations before dispatch. The key includes run, node, attempt epoch, operation and sequence. HTTP requests carry `Idempotency-Key` where supported. Remote deduplication depends on the upstream service. Resume supplies a summary of completed operations. `thread.rollback_preview` and the final rollback result report irreversible and uncertain effects for all three local rollback modes.

## Guardrails and tool discovery

The protocol validator checks DAG dependencies, routing, retry ancestry, artifact references and approval paths. The daemon adds workspace rules and deterministic risk analysis on validation, save, launch and resume. Launch recomputes the frozen fingerprint from the executable definition after edits. After a restart, resume checks the saved YAML against the stored fingerprint, the node topology and any effective command overrides before changing run or workspace state. A missing or inconsistent snapshot blocks execution. Gate rejection remains available. Literal command operands matching protected patch paths trigger a Gate warning, elevated to an error in strict workspaces. This static check does not execute shell substitutions. The actual command and patch exits enforce their respective rules independently, including after approval.

Inbox grants are revocable session rules. Updates preserve rule origin. User deletion and session revocation use separate predicates. A command grant requires an exact harness, verb and working directory. Shell chains and interpreter wrappers stay interactive. An MCP grant matches the server ID and raw tool name. Matching guardrail rules use `Deny > Ask > Allow`, including argument conditions. A session grant can satisfy a tool’s default `Ask` but cannot override an explicit guardrail `Ask`, a tool-level `Deny`, a surface restriction or schema quarantine. Dispatch checks policy again after connecting to the server and after inbox approval. Legacy hash-only records retain their approval history and quarantine state but stay out of the catalog until the server supplies an input schema. An empty string marks missing metadata, while `{}` is a valid schema. The cached progressive catalog exposes pinned tools and all tools from mentioned servers directly, unlocks up to eight hits per search for the run, and sends tool-list notifications only when the harness advertises support. Direct and nested calls share the same policy, approval and audit path.

## SmallModel

Each daemon shares one `state.small_model` across workspaces. Callers pass a task instruction and just the input required for that task. The daemon creates no thread, run, tool session or CLI process for these calls. Features choose their own fallback when inference fails.

```rust
let summary = state.small_model.generate("Summarize in one sentence", text).await?;

#[derive(serde::Deserialize)]
struct Intent {
    category: String,
}

let intent = state.small_model
    .generate_json::<Intent>("Return an object with a string field named category", text)
    .await?;
```

The service subscribes to `ProviderVault` before reading the initial catalog. Successful provider saves and deletions signal a private `watch<()>` channel. The existing client broadcast continues independently. The first reader after a change rebuilds the ordered list. A background task persists it atomically to `small-model.json` in the daemon home. Only provider IDs, model IDs and tiers are cached. Startup reconstructs the list from Gateway, using any valid cache to preserve same-tier order.

The ranking rules and runtime limits live in `crates/legato-daemon/src/infra/small_model/config.rs`. Exact IDs take precedence over name tokens. Unknown models come last. Each request holds one of three permits through the entire chain. Every attempt targets a single configured provider and model through Gateway, with five seconds for the upstream response including its body. The request ends on success, invalid input, cancellation or exhaustion. A typed JSON call advances when a response fails deserialization. Gateway manages provider health. Model cooldowns expire in memory without changing the saved order.

Run `cargo test -p legato-daemon --lib small_model` to exercise the service against local HTTP fixtures.

## Automatic thread titles

A chat client creates an ordinary thread with `thread.create.title_is_placeholder = true` and supplies the uncombined composer text in `run.start.title_input`. The usual `prompt` can include attachments. It is never used as a fallback for the title request. The server keeps a 36-character preview until a title is available. Named threads and existing rows default to `manual`, including pre-migration events.

The message repository checks for previous user messages and inserts the prompt inside one immediate SQLite transaction. After a successful run start, only the first send in a single, compare or discuss chat can launch a background title task. Stopping the daemon cancels outstanding tasks. No subsequent turn or restart retries a failed job.

`ThreadService` checks eligibility, asks its title module for a single-line result and persists it only while the source remains `placeholder`. The module redacts known credential patterns, limits input to 1,000 characters and uses the shared `SmallModel.generate` fallback chain. Title policy lives in `crates/legato-daemon/src/services/thread/title/config.rs`.

`thread.rename` takes `thread_id` and `title` and always marks the title as manual. Both paths publish `ThreadUpdated` after a successful write. A title change alone does not change the conversation's position in the activity list.

Run `cargo test -p legato-daemon --lib services::thread` for deterministic coverage. To test real inference, sign in to the Codex CLI, set `LEGATO_TEST_CODEX_MODEL` to an available model ID and run `cargo test -p legato-daemon --lib live_codex_thread_title -- --ignored --nocapture`. This opt-in test consumes quota for three synthetic messages. A test-only loopback adapter passes Gateway requests to ephemeral Codex threads and checks the saved titles under the normal five-second deadline.
