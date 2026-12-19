# Legato v2 Architecture

## Repository Layout

Single Cargo workspace + thin NSH frontend:

```text
legato/
├── Cargo.toml                  # Single workspace (strict clippy, forbid unsafe, deny unwrap_used)
├── crates/
│   ├── legato-protocol/        # 6 domain models, ErrorCode, 3-node DAG YAML, JSON-RPC 2.0 + TS generator
│   ├── legato-db/              # Clean 15-table SQLite WAL + FTS5 store + SHA-256 blob deduplication
│   ├── legato-daemon/          # Resident async daemon (`legatod`) + UDS/WS push transport + DaemonClient
│   └── legato-cli/             # CLI (`legato`: daemon, ping, status, agents, threads, export-types)
├── ext/legato-native/          # Thin NSH 0.10.0 native bridge (zero SQLite, zero polling)
├── ui/
│   ├── generated/protocol.ts   # Auto-generated from crates/legato-protocol (verified in CI)
│   ├── design.ts               # Strict 4px grid, 5 font sizes, 3 weights, semantic theme.json palette
│   ├── i18n/                   # Built-in zh-CN & en-US dictionaries + ErrorCode mapper + Longbridge sync
│   ├── transport/daemon.ts     # NativeDaemonTransport (UDS push) + WebSocketDaemonTransport
│   ├── stores/                 # 6 domain stores via NSH context() + pure testable logic & push reducer
│   └── components/             # Idiomatic nsh-longbridge screens (Sidebar, Header, Composer, Timeline, ...)
├── App.tsx                     # Thin root window + <AppProviders> + <Toaster />
└── tests/                      # Clean Node native unit tests (zero root pollution)
```

## Transport & Zero-Polling Event Flow

```text
NSH UI (6 Domain Stores via context())
   │
   ├── Desktop: ext/legato-native (Daemon.call + async Daemon.nextEvent)
   │      └── Unix Domain Socket (NDJSON multiplexed RpcRequest / WireFrame)
   │
   └── Remote / Mobile / Web: WebSocketDaemonTransport
          └── Loopback/Tunnel WS (Bearer token auth, identical WireFrame JSON)
                 │
                 ▼
          legatod (crates/legato-daemon)
            ├── Router (21 typed RPC methods + daemon.hello version handshake)
            ├── RunEngine (polymorphic: single | discuss | compare | dag + human gate suspend/resume)
            ├── AgentRegistry (local CLI probe + AgentCapabilities + built-in Studio Demo)
            └── Store (crates/legato-db: 15 SQLite tables + WAL + FTS5 + SHA-256 blob_store)
```

## The 15 SQLite Tables

1. `workspaces` — top-level Calm Studio or Engineering ADE directories
2. `projects` — Git repositories or folders scoped inside a workspace
3. `threads` — user-facing conversation and task container
4. `runs` — polymorphic execution (`single | discuss | compare | dag`)
5. `run_nodes` — individual `agent`, `command`, or `gate` steps inside a run
6. `messages` (+ `messages_fts` virtual index & sync triggers) — full-text searchable history
7. `events` — append-only execution audit log
8. `snapshots` — pre/post-run rollback checkpoints
9. `blob_store` — SHA-256 content-addressed deduplicated diffs and artifacts
10. `patches` — first-class `Patch & Verify` deliverables
11. `review_comments` — inline file/line review threads on patches
12. `approvals` — unified approval queue with idempotent state transitions
13. `rules_memory` — scoped (`global | project | thread`) instructions, preferences, decisions, and facts
14. `native_bindings` — Legato thread ↔ native CLI session ID mapping
15. `workflow_defs` — declarative YAML DAG definitions with optional cron schedule columns
