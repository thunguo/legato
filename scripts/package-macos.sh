#!/bin/bash
# Local Apple Silicon / Intel development package. Run on the target architecture.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:-.nsh/out}"
cargo build --release --locked --manifest-path runtime/Cargo.toml
if ! test -f runtime/bridge/node_modules/@anthropic-ai/claude-agent-sdk/package.json; then
  npm ci --prefix runtime/bridge --omit=optional --ignore-scripts --no-audit --no-fund
fi
export CARGO_PROFILE_RUNNER_LTO=false CARGO_PROFILE_RUNNER_CODEGEN_UNITS=16 CARGO_PROFILE_RUNNER_OPT_LEVEL=2
nsh package --target macos -o "$out"
app="$out/Legato.app"
contents="$app/Contents"
install -m 755 "${CARGO_TARGET_DIR:-runtime/target}/release/legato-runtime" "$contents/MacOS/legato-runtime"
dest="$contents/Resources/bridge"
mkdir -p "$dest"
cp runtime/bridge/{claude.mjs,package.json,package-lock.json} "$dest/"
ditto runtime/bridge/node_modules "$dest/node_modules"
cp ui/icons/LICENSE.* "$contents/Resources/"
codesign --force --sign - "$contents/MacOS/legato-runtime"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
"$contents/MacOS/legato-runtime" doctor

