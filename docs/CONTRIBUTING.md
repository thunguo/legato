# Contributing to Legato v2

## Toolchain Requirements

- **Rust** (stable, edition 2024) with `rustfmt` and `clippy`
- **Node.js** (>= 22, used for fast native `node --test` frontend unit tests)
- **Native Shell (`nsh` >= 0.10.0)** for running and packaging the desktop UI (`nsh dev`)
- **Python 3** for `scripts/setup-nsh.py`
- Optional: `just` task runner (see `justfile`)

## Local Development Loop

```bash
# Format & lint Rust (zero warnings, zero unwrap_used, forbid unsafe)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run all Rust unit + real UDS/WebSocket integration tests
cargo test --workspace

# Regenerate & verify TypeScript protocol contracts after editing crates/legato-protocol
cargo run -p legato-cli -- export-types
cargo run -p legato-cli -- export-types --check

# Run frontend logic, push reducer, and bilingual i18n unit tests
node --test tests/*.test.mjs
```

## Coding Standards

1. **Rust Safety**: `unsafe_code = "forbid"`, `clippy::unwrap_used = "deny"`, `clippy::dbg_macro = "deny"`. Return structured `RpcError` with an `ErrorCode` — never localized prose from backend crates.
2. **Protocol Single Source of Truth**: All wire types live in `crates/legato-protocol`. Run `legato export-types` whenever changing RPC structs or `ErrorCode` variants.
3. **NSH & Longbridge Idioms**: Use semantic tokens from `ui/theme.json` and `ui/design.ts`. Never introduce polling timers (`setInterval`) to talk to `legatod`; consume the push stream via `ui/stores/`.
4. **Bilingual Parity**: Every user-visible string must exist in both `zhCN` and `enUS` inside `ui/i18n/dictionary.ts` (enforced automatically by `tests/i18n.test.mjs`).
5. **Clean Tests**: Place tests inside `crates/*/src` or `tests/`. Never create temporary test files in the repository root or regex-mutate TSX files during tests.
