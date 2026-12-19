#!/bin/bash
# Capture a fresh, isolated native run. Never rewrite the approved reference.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
base=${1:-"$here/../../legato-gallery/baselines"}
if [[ ! -d "$base" ]]; then
  echo "Usage: bash playground/visual-check.sh BASELINE_DIRECTORY [EXISTING_CAPTURE_DIRECTORY]" >&2
  exit 2
fi
work=$(mktemp -d "${TMPDIR:-/tmp}/Legato-visual.XXXXXXXX")
trap 'rm -f -- "$work/compare"; rmdir "$work" 2>/dev/null || true' EXIT
if [[ $# -ge 2 ]];then
  actual=$2
else
  actual=$work/captures
  printf 'Captures: %s\n' "$actual"
  LEGATO_TEST_SHOTS="$actual" bash "$here/run.sh" visual
fi
xcrun swiftc -O "$here/compare.swift" -o "$work/compare"
"$work/compare" "$base" "$actual"
