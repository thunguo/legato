#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SPECS_DIR="$REPO_ROOT/docs/specs"

SPECS=(
  "run_scheduler_handoff.qnt"
  "compare_worktree_lease.qnt"
  "attention_bus_outbox.qnt"
)

run_quint() {
  if [ -n "${QUINT_BIN:-}" ]; then
    "$QUINT_BIN" "$@"
  elif command -v quint >/dev/null 2>&1; then
    quint "$@"
  else
    npx --yes @informalsystems/quint@0.35.0 "$@"
  fi
}

MAX_SAMPLES="${QUINT_MAX_SAMPLES:-10000}"
MAX_STEPS="${QUINT_MAX_STEPS:-12}"

for spec in "${SPECS[@]}"; do
  path="$SPECS_DIR/$spec"
  if [ ! -f "$path" ]; then
    echo "ERROR: Missing Quint spec $path" >&2
    exit 1
  fi
  echo "==> [quint typecheck] $spec"
  run_quint typecheck "$path"
  echo "==> [quint run] $spec (max-samples=$MAX_SAMPLES, max-steps=$MAX_STEPS)"
  run_quint run "$path" \
    --max-samples="$MAX_SAMPLES" \
    --max-steps="$MAX_STEPS" \
    --invariant=allInvariants
done

echo "OK: All ${#SPECS[@]} Quint concurrency specifications verified."
