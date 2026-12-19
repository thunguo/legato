# Legato v2

> **Multi-Agent Studio & Engineering Agent Development Environment (ADE)**
> Built with a single Rust Workspace (`legatod` + SQLite WAL/FTS5) and Native Shell (`NSH` + `nsh-longbridge`).

Legato v2 unifies everyday calm focus with engineering-grade multi-agent orchestration:

- **Progressive UI (`Calm Studio` ↔ `Engineering ADE`)**: Minimal thread-first workspace for everyday tasks; unlock `Patch & Verify`, `DAG Canvas ↔ YAML`, `Compare & Fuse`, and `Worktree` isolation on demand.
- **Polymorphic `Run` Engine**: One consistent concept covers `single` (1 agent), `compare` (2–4 parallel agents), `discuss` (multi-perspective synthesis), and declarative 3-node-kind `dag` (`agent` / `command` / `gate`).
- **Zero-Polling Real-Time Architecture**: `legatod` streams events over Unix Domain Socket (desktop) and optional authenticated loopback WebSocket (`--ws-port`), backed by 15 strongly typed SQLite tables (WAL + FTS5).
- **Click-First & Bilingual from Day 1**: First-class `zh-CN` and `en-US` i18n, structured `ErrorCode` contracts shared across Rust and TypeScript (`ui/generated/protocol.ts`), zero hover-only traps, and safe input handling.

## Quick Start

```bash
# 1. Verify Rust workspace, strict Clippy, tests, and TS contract sync
cargo test --workspace
cargo run -p legato-cli -- export-types --check
node --test tests/*.test.mjs

# 2. (Optional) Start legatod standalone with loopback WebSocket enabled
cargo run -p legato-daemon --bin legatod -- --ws-port 7337

# 3. Prepare NSH overrides and launch desktop app (requires `nsh` CLI >= 0.10.0)
python3 scripts/setup-nsh.py
nsh dev
```

## Documentation

- [Architecture](docs/ARCHITECTURE.md) — Crates, 15-table SQLite schema, UDS/WS push protocol, and 6 UI domain stores.
- [Product Spec](docs/PRODUCT.md) — 6 Core Concepts, progressive Calm/Engineering modes, and interaction guarantees.
- [Contributing](docs/CONTRIBUTING.md) — Dev workflow, `just` commands, lint gates, and PR checklist.
