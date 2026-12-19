# Legato v2 Contributor Task Runner

default:
    @just --list

# Prepare local NSH 0.10.0 dependency overrides safely
setup:
    python3 scripts/setup-nsh.py

# Run legatod daemon in the foreground (optional loopback WS on port 7337)
daemon:
    cargo run -p legato-daemon --bin legatod -- --ws-port 7337

# Run legato_context MCP server over stdio against running legatod
mcp:
    cargo run -p legato-cli -- mcp

# Launch the NSH desktop app in dev mode
dev:
    nsh dev

# Export TypeScript protocol contracts from Rust
types:
    cargo run -p legato-cli -- export-types

# Verify ui/generated/protocol.ts matches crates/legato-protocol
types-check:
    cargo run -p legato-cli -- export-types --check

# Format all Rust crates
fmt:
    cargo fmt --all

# Check formatting, strict Clippy, protocol sync, and design/a11y audit
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo run -p legato-cli -- export-types --check
    node --test tests/design_audit.test.mjs

# Run all Rust unit/integration/perf tests + Node frontend logic & design audit tests
test:
    cargo test --workspace
    node --test tests/*.test.mjs

# Run Rust high-throughput & large-repo performance tests only
perf:
    cargo test -p legato-daemon perf_tests -- --nocapture

# Build signed/notarized (or unsigned local) macOS release archive
release-macos:
    bash scripts/release-macos.sh

# Full CI gate
ci: check test
