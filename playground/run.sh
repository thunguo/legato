#!/bin/bash
# NSH confines imports to the application root. Stage only the shared views,
# their assets and the isolated entry. The product tree stays untouched.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
nsh=${NSH_BIN:-$(command -v nsh || true)}
if [[ -z "$nsh" && -x "$root/../../work/nsh/bin/nsh" ]]; then
  nsh="$root/../../work/nsh/bin/nsh"
fi
if [[ -z "$nsh" ]]; then
  echo "Native Shell 0.9+ is required. Set NSH_BIN to its executable." >&2
  exit 1
fi
if [[ "$nsh" != /* ]]; then
  nsh="$(cd "$(dirname "$nsh")" && pwd)/$(basename "$nsh")"
fi
mkdir -p "$here/.nsh"
export CARGO_TARGET_DIR="$here/.nsh/target"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_PROFILE_RUNNER_LTO=false CARGO_PROFILE_RUNNER_CODEGEN_UNITS=16 CARGO_PROFILE_RUNNER_OPT_LEVEL=2
stage=$(mktemp -d "$here/.nsh/stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage"/{playground,assets,ui/icons}
cp "$here"/{nsh.json,tsconfig.json} "$stage/"
echo 'import "./playground/App";' > "$stage/App.tsx"
cp "$here"/{App.tsx,Preview.tsx,ControlSamples.tsx,scenario.ts} "$stage/playground/"
cp "$root"/ui/{common.tsx,surfaces.tsx,controls.tsx,navigationMenu.tsx,searchPanel.tsx,icons.ts,windowBar.ts,agentScore.tsx} "$stage/ui/"
cp "$root"/ui/icons/*.svg "$stage/ui/icons/"
cp "$root"/assets/{Legato.png,Legato-1024.png} "$stage/assets/"
cd "$stage"
case "${1:-package}" in
  check) "$nsh" check ;;
  test|native)
    cp "$here/checks.tsx" Playground.test.tsx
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
    app="$here/.nsh/out/Legato Playground.app"
    if [[ ${1:-package} == package ]]; then
      "$nsh" check
      "$nsh" package --target macos -o "$here/.nsh/out"
      cp "$root"/ui/icons/LICENSE.* "$app/Contents/Resources/"
      codesign --force --sign - "$app"
    fi
    "$nsh" build --release
    cmp .nsh/out/bundle.nshc "$app/Contents/Resources/nsh/bundle.nshc"
    codesign --verify --deep --strict "$app"
    [[ $(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist") == com.legato.playground ]]
    [[ ! -e "$app/Contents/MacOS/legato-runtime" && ! -e "$app/Contents/Resources/bridge" ]]
    printf 'Verified %s\n' "$app" ;;
  *) echo "Usage: bash playground/run.sh [check|test|native|package|package-check]" >&2; exit 2 ;;
esac
