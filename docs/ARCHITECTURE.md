# Legato v2 Architecture

## Repository Layout

Single Cargo workspace (`unsafe_code = "forbid"`, `clippy::unwrap_used = "deny"`, `clippy::dbg_macro = "deny"`) + thin NSH frontend:

```text
legato/
├── Cargo.toml                         # Unified 5-crate workspace + strict lints
├── crates/
│   ├── legato-protocol/               # 6 domain models, ErrorCode, 3-node DAG YAML, JSON-RPC 2.0 + TS generator
│   ├── legato-db/                     # Clean 15-table SQLite WAL + FTS5 + SHA-256 blob_store
│   ├── legato-daemon/                 # Resident async Tokio daemon (`legatod`)
│   │   ├── src/transport.rs           # Full-duplex UDS NDJSON + Bearer-authenticated loopback WS push
│   │   ├── src/client.rs              # Multiplexed DaemonClient + automatic hot-upgrade handshake
│   │   ├── src/router.rs              # 40+ typed RPC methods (zero untyped Value spaghetti)
│   │   ├── src/run_engine.rs          # Polymorphic Run engine (single/compare/discuss/parallel-layer DAG)
│   │   ├── src/adapter.rs             # Real streaming CLI adapters (Claude/Codex/ACP) + Magpie probe & setup
│   │   ├── src/context_spine.rs       # HotResume vs CrossAgentPacket handoff + AGENTS.md/CLAUDE.md discovery
│   │   ├── src/mcp.rs                 # Standard stdio `legato_context` MCP server (4 precision tools)
│   │   ├── src/sandbox.rs             # Precision path safety (allows `.github/**`/`.gitignore`, blocks `.env`/`*.key`)
│   │   ├── src/isolation.rs           # DirectSnapshot atomic rollback, per-candidate Git Worktree / APFS CoW, IDE jump
│   │   ├── src/diff_hunks.rs          # Pure-Rust Unified Diff Hunk parser, selective Hunk filter, MixByFile extractor
│   │   ├── src/workflows.rs           # Built-in templates, `.legato/workflows/*.yaml` sync, 5-field Cron scheduler
│   │   ├── src/terminal.rs            # Native `$SHELL` OSC-133 command blocks + automatic secret redactor
│   │   ├── src/git_ops.rs             # Minimal Git (stage/silent commit/push/worktrees) + `gh`/`glab` context fetch
│   │   └── src/perf_tests.rs          # Hot-upgrade handoff, 500-file repo scan/snapshot, 1k FTS5 + 50 concurrent RPC stress tests
│   └── legato-cli/                    # `legato` CLI (`daemon`, `status`, `ping`, `agents`, `threads`, `mcp`, `export-types`)
├── ext/legato-native/                 # Thin NSH 0.10.0 bridge (zero SQLite, zero polling, auto hot-upgrade)
├── ui/
│   ├── generated/protocol.ts          # Auto-generated from Rust (enforced in CI via `export-types --check`)
│   ├── design.ts                      # Locked 4px spacing grid, 5 font sizes, 3 weights, semantic `theme.json`
│   ├── i18n/                          # Built-in zh-CN & en-US dictionaries + ErrorCode translator + Longbridge sync
│   ├── transport/daemon.ts            # NativeDaemonTransport (UDS push) + WebSocketDaemonTransport
│   ├── stores/                        # 6 focused NSH context() stores + PushEventBatcher (32ms) + pure logic modules
│   └── components/                    # Idiomatic nsh-longbridge views (Sidebar, Header, Composer, Timeline, RightWorkspace, TerminalDock, ApprovalInbox, RulesView, OnboardingCard, SettingsView)
├── scripts/
│   ├── setup-nsh.py                   # Safe NSH 0.10.0 override setup (respects local `.cargo/config.toml`)
│   └── release-macos.sh               # macOS release build, hardened-runtime codesign, notarization & checksum
└── tests/                             # Node native tests: composer, dag, deltaBatcher, design_audit, fuse, i18n, inbox, pushReducer
```

## Zero-Polling Push & Hot-Upgrade Handshake

```text
NSH UI (6 Domain Stores + 32ms PushEventBatcher)
   │
   ├── Desktop: ext/legato-native (Daemon.call + async Daemon.nextEvent)
   │      ├── Auto handshake: `daemon.hello` -> if outdated & idle, auto `daemon.shutdown_for_upgrade` -> spawn fresh `legatod`
   │      └── Unix Domain Socket (multiplexed NDJSON RpcRequest / WireFrame)
   │
   └── Remote / Mobile / Web: WebSocketDaemonTransport
          └── Authenticated WS (`Authorization: Bearer <token>` or `?token=...`)
                 │
                 ▼
          legatod (Tokio Async Runtime)
            ├── RunEngine + Live Context Spine + Isolation (DirectSnapshot / Worktree / APFS CoW)
            ├── AgentRegistry (Claude / Codex / ACP streaming + Magpie setup)
            ├── TerminalManager (OSC-133 + secret redaction) + Minimal Git / gh / glab
            ├── `legato_context` MCP (`legato mcp`)
            └── SQLite WAL + FTS5 (strictly 15 core data tables + `messages_fts`)
```

## The 15 SQLite Core Tables

1. `workspaces` — Calm Studio / Engineering ADE roots
2. `projects` — Git repositories inside a workspace
3. `threads` — primary conversation & task container
4. `runs` — polymorphic execution (`single | discuss | compare | dag`)
5. `run_nodes` — `agent`, `command`, or `gate` nodes (with per-candidate `worktree_path`)
6. `messages` (+ `messages_fts` virtual index & triggers) — full-text + CJK searchable history
7. `events` — append-only run & handoff audit log
8. `snapshots` — atomic pre/post-run rollback manifests
9. `blob_store` — SHA-256 content-addressed deduplicated blobs
10. `patches` — first-class `Patch & Verify` records
11. `review_comments` — inline file/line review threads
12. `approvals` — unified inbox with idempotent transitions & batch similar-in-thread support
13. `rules_memory` — 3-layer (`global | project | thread`) rules, preferences, decisions (`source_run_id`), and facts
14. `native_bindings` — `thread_id × agent_id` to native CLI session IDs for `HotResume`
15. `workflow_defs` — saved declarative workflows with validated 5-field cron schedules
