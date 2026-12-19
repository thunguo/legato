# Legato v2 Contributor Task Runner

default:
    @just --list

# Prepare local NSH 0.10.0 dependency overrides safely
setup:
    python3 scripts/setup-nsh.py

# Run legatod daemon in the foreground (optional loopback WS on port 7337)
daemon:
    cargo run -p legato-daemon --bin legatod -- --ws-port 7337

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

# Check formatting + strict Clippy lints across all crates
check:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo run -p legato-cli -- export-types --check

# Run Rust + Node unit and integration tests
test:
    cargo test --workspace
    node --test tests/*.test.mjs

# Full CI gate
ci: check test
