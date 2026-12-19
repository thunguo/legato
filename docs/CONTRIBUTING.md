# Contributing to Legato v2

## Toolchain Requirements

- **Rust** (stable, edition 2024) with `rustfmt` and `clippy`
- **Node.js** (>= 22, native `node --test` runner — zero npm install required for unit & audit tests)
- **Native Shell (`nsh` >= 0.10.0)** for desktop dev (`nsh dev`) and macOS `.app` builds
- **Python 3** for `scripts/setup-nsh.py`
- Optional: `just` task runner (see [justfile](../justfile))

## Standard Verification Loop

```bash
# 1. Rust formatting & strict Clippy (0 warnings, forbid unsafe, deny unwrap_used)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# 2. Rust unit, integration, MCP, hot-upgrade & performance stress tests
cargo test --workspace

# 3. Protocol contract sync (re-run without --check after editing crates/legato-protocol)
cargo run -p legato-cli -- export-types --check

# 4. Frontend logic, bilingual i18n parity, DeltaBatcher & automated design/a11y audit
node --test tests/*.test.mjs
```

## Architecture & Review Rules

1. **Structured Errors Only**: Backend crates return `RpcError` with an `ErrorCode` — never localized prose. Add matching `zh-CN` and `en-US` translations in `ui/i18n/dictionary.ts` (enforced by `tests/i18n.test.mjs`).
2. **Single Protocol Source of Truth**: Edit types in `crates/legato-protocol` and run `cargo run -p legato-cli -- export-types` so `ui/generated/protocol.ts` stays in sync.
3. **Zero Polling & Semantic Design Tokens**: Never introduce `setInterval` polling, raw hex colors, hardcoded numeric typography/spacing literals, or hover-only selection traps in UI components (enforced automatically by `tests/design_audit.test.mjs`).
4. **Accessibility First**: Every `<Input>`, `<Textarea>`, `<Select>`, and `<ToggleGroup>` must declare a localized `accessibilityLabel`.
5. **Release Packaging (macOS)**: Use `bash scripts/release-macos.sh` (set `CODESIGN_IDENTITY` and `NOTARY_PROFILE` for signed & notarized distribution builds).
