#!/usr/bin/env bash
# Legato v2 macOS Release Packaging, Code Signing, and Notarization Script.
#
# Usage:
#   ./scripts/release-macos.sh                 # Build unsigned local release bundle
#   CODESIGN_IDENTITY="Developer ID Application: ..." \
#   NOTARY_PROFILE="legato-notary" \
#   ./scripts/release-macos.sh                 # Build, codesign, notarize, and staple
#
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="${ROOT_DIR}/dist"
VERSION="$(python3 -c 'import json; print(json.load(open("nsh.json"))["version"])')"
ARCH="$(uname -m)"

cd "${ROOT_DIR}"

echo "==> [1/5] Verifying protocol contracts & release gates"
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p legato-cli -- export-types --check
node --test tests/*.test.mjs

echo "==> [2/5] Building release Rust binaries (legatod + legato)"
cargo build --release -p legato-daemon --bin legatod -p legato-cli --bin legato

echo "==> [3/5] Preparing NSH desktop bundle"
mkdir -p "${DIST_DIR}"
if command -v nsh >/dev/null 2>&1; then
  python3 scripts/setup-nsh.py
  nsh build --release
  APP_BUNDLE="$(find "${ROOT_DIR}/build" "${ROOT_DIR}/.nsh" -maxdepth 4 -name "Legato.app" -type d 2>/dev/null | head -n 1 || true)"
else
  echo "WARN: 'nsh' CLI not found on PATH; skipping .app GUI build and packaging daemon/CLI release archive only."
  APP_BUNDLE=""
fi

if [[ -n "${APP_BUNDLE}" && -d "${APP_BUNDLE}" ]]; then
  STAGE_APP="${DIST_DIR}/Legato.app"
  rm -rf "${STAGE_APP}"
  cp -R "${APP_BUNDLE}" "${STAGE_APP}"
  mkdir -p "${STAGE_APP}/Contents/MacOS"
  cp "${ROOT_DIR}/target/release/legatod" "${STAGE_APP}/Contents/MacOS/legatod"
  cp "${ROOT_DIR}/target/release/legato" "${STAGE_APP}/Contents/MacOS/legato"

  if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
    echo "==> [4/5] Signing Legato.app with hardened runtime"
    codesign --force --deep --options runtime --timestamp --sign "${CODESIGN_IDENTITY}" "${STAGE_APP}"
    codesign --verify --deep --strict --verbose=2 "${STAGE_APP}"
  else
    echo "==> [4/5] Skipping codesign (set CODESIGN_IDENTITY to enable)"
  fi

  ARCHIVE="${DIST_DIR}/Legato-${VERSION}-macos-${ARCH}.zip"
  rm -f "${ARCHIVE}"
  ditto -c -k --sequesterRsrc --keepParent "${STAGE_APP}" "${ARCHIVE}"

  if [[ -n "${NOTARY_PROFILE:-}" && -n "${CODESIGN_IDENTITY:-}" ]]; then
    echo "==> [5/5] Submitting to Apple Notary Service & stapling"
    xcrun notarytool submit "${ARCHIVE}" --keychain-profile "${NOTARY_PROFILE}" --wait
    xcrun stapler staple "${STAGE_APP}"
    rm -f "${ARCHIVE}"
    ditto -c -k --sequesterRsrc --keepParent "${STAGE_APP}" "${ARCHIVE}"
  else
    echo "==> [5/5] Skipping notarization (set NOTARY_PROFILE + CODESIGN_IDENTITY to enable)"
  fi

  shasum -a 256 "${ARCHIVE}" > "${ARCHIVE}.sha256"
  echo "Release archive ready: ${ARCHIVE}"
else
  CLI_ARCHIVE="${DIST_DIR}/legato-daemon-${VERSION}-macos-${ARCH}.tar.gz"
  tar -czf "${CLI_ARCHIVE}" -C "${ROOT_DIR}/target/release" legatod legato
  shasum -a 256 "${CLI_ARCHIVE}" > "${CLI_ARCHIVE}.sha256"
  echo "Daemon + CLI archive ready: ${CLI_ARCHIVE}"
fi
