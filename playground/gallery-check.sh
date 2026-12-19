#!/bin/bash
# Compare only files shared with the public Gallery. Never import a demo runtime.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
gallery=${1:-"$root/../legato-gallery"}
if [[ ! -f "$gallery/ui/runViews.tsx" ]]; then
  echo "Usage: bash playground/gallery-check.sh /path/to/legato-gallery" >&2
  exit 2
fi
python3 - "$root" "$gallery" <<'PY'
from pathlib import Path
import sys

product, gallery = map(Path, sys.argv[1:])
shared = sorted(
    f.relative_to(gallery) for folder in ("ui", "assets")
    for f in (gallery / folder).rglob("*")
    if f.is_file() and not f.name.startswith(".")
)
shared += [Path("playground") / name for name in (
    "App.tsx", "ControlSamples.tsx", "Preview.tsx", "Specimens.tsx",
    "scenario.ts", "visual.tsx.in", "compare.swift",
)]
errors = []
for name in shared:
    source = product / name
    expected = (gallery / name).read_bytes()
    actual = source.read_bytes() if source.is_file() else None
    if name == Path("ui/coordination.ts"):
        # Legato owns the full runtime types. The gallery needs only Ticket.
        same = actual is not None and expected.strip() in actual
    else:
        same = actual == expected
    if not same:
        errors.append(str(name))
if errors:
    raise SystemExit("Review component changes:\n" + "\n".join(errors))
print(f"Matched {len(shared)} shared component, example and asset files.")
PY
