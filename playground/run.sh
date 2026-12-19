#!/bin/bash
# NSH confines imports to the application root. Stage only the shared views,
# their assets and the isolated entry. The product tree stays untouched.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
python3 "$root/scripts/setup-nsh.py"
nsh=${NSH_BIN:-$(command -v nsh || true)}
if [[ -z "$nsh" && -x "$root/../../work/nsh/bin/nsh" ]]; then
  nsh="$root/../../work/nsh/bin/nsh"
fi
if [[ -z "$nsh" ]]; then
  echo "Native Shell 0.10+ is required. Set NSH_BIN to its executable." >&2
  exit 1
fi
if [[ "$nsh" != /* ]]; then
  nsh="$(cd "$(dirname "$nsh")" && pwd)/$(basename "$nsh")"
fi
mkdir -p "$here/.nsh"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/.nsh/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_PROFILE_RUNNER_LTO=false CARGO_PROFILE_RUNNER_CODEGEN_UNITS=16 CARGO_PROFILE_RUNNER_OPT_LEVEL=2
stage=$(mktemp -d "$here/.nsh/stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage"/{playground,assets,ui/icons}
cp "$root/ui/theme.json" "$stage/ui/"
cp "$here"/{nsh.json,tsconfig.json} "$stage/"
echo 'import "./playground/App";' > "$stage/App.tsx"
cp "$here"/{App.tsx,Preview.tsx,ControlSamples.tsx,Specimens.tsx,scenario.ts} "$stage/playground/"
cp "$root"/ui/{common.tsx,design.ts,brandPalette.ts,coordination.ts,patterns.tsx,runViews.tsx,surfaces.tsx,controls.tsx,navigationMenu.tsx,searchPanel.tsx,icons.ts,windowBar.ts,agentScore.tsx} "$stage/ui/"
cp "$root"/ui/icons/*.svg "$stage/ui/icons/"
cp "$root"/assets/{Legato.png,Legato-1024.png} "$stage/assets/"
cd "$stage"
case "${1:-package}" in
  check) "$nsh" check ;;
  test|native|visual)
    if [[ $1 == visual ]]; then
      : "${LEGATO_TEST_SHOTS:?Set LEGATO_TEST_SHOTS to an absolute output folder}"
      mkdir -p "$LEGATO_TEST_SHOTS"
      # Only the fixture's stopwatch is synthetic. Do not mask any part of the captured UI.
      sed 's/time: Date.now() - origin/time: (seq-1)*250/' "$here/scenario.ts" > playground/scenario.ts
      python3 - "$here/visual.tsx.in" "$LEGATO_TEST_SHOTS" <<'PY'
from pathlib import Path
import sys,json
Path('Visual.test.tsx').write_text(Path(sys.argv[1]).read_text().replace("SHOTS",json.dumps(str(Path(sys.argv[2]).resolve()))))
PY
      "$nsh" test --target macos Visual.test.tsx "${@:2}"
      exit
    fi
    sed 's|from "../ui/|from "./ui/|g' "$here/checks.tsx" >Playground.test.tsx
    if [[ $1 == native ]]; then
      cp "$here/capture.tsx" Capture.test.tsx
    fi
    "$nsh" check
    if [[ $1 == native ]]; then
      "$nsh" test --target macos Capture.test.tsx
    else
      "$nsh" test
    fi ;;
  package|package-check)
    app="$here/.nsh/out/Legato Gallery.app"
    if [[ ${1:-package} == package ]]; then
      "$nsh" check
      "$nsh" package --target macos -o "$here/.nsh/out"
      cp "$root"/ui/icons/LICENSE.* "$app/Contents/Resources/"
      codesign --force --sign - "$app"
    fi
    "$nsh" build --release
    cmp .nsh/out/bundle.nshc "$app/Contents/Resources/nsh/bundle.nshc"
    codesign --verify --deep --strict "$app"
    [[ $(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") == com.legato.gallery ]]
    [[ ! -e "$app/Contents/MacOS/legato-runtime" && ! -e "$app/Contents/Resources/bridge" ]]
    printf 'Verified %s\n' "$app" ;;
  *) echo "Usage: bash playground/run.sh [check|test|native|visual|package|package-check]" >&2; exit 2 ;;
esac
