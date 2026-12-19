#!/bin/bash
# Product-entry checks use an in-memory runtime, no native bridge or live workspaces.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
python3 "$root/scripts/setup-nsh.py"
nsh=${NSH_BIN:-$(command -v nsh || echo "$root/../../work/nsh/bin/nsh")}
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/.nsh/target}"
export CARGO_BUILD_JOBS=2 CARGO_PROFILE_RUNNER_LTO=false CARGO_PROFILE_RUNNER_CODEGEN_UNITS=16 CARGO_PROFILE_RUNNER_OPT_LEVEL=2
mkdir -p "$here/.nsh/routes"
stage=$(mktemp -d "$here/.nsh/routes/app.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage"/{docs/design/reference,assets,ui}
cp "$root/ui/theme.json" "$stage/ui/"
cp "$here"/{nsh.json,tsconfig.json} "$root/App.tsx" "$stage/"
cp "$root/ui/"*.{ts,tsx} "$stage/ui/"
cp -R "$root/ui/icons" "$stage/ui/"
cp "$root"/docs/design/reference/Legato-{Light,Dark}.svg "$stage/docs/design/reference/"
cp "$root"/assets/{Legato,Legato-1024}.png "$stage/assets/"
sed 's|from "legato-native"|from "./demoRuntime"|' "$root/ui/client.ts" > "$stage/ui/client.ts"
cp "$here/demoRuntime.ts" "$stage/ui/"
if [[ ${1:-test} == native ]]; then
  cp "$here/routes.tsx" "$stage/Routes.test.tsx"
else
  sed 's/await app.screenshot(.*\.png")/void tag/' "$here/routes.tsx" > "$stage/Routes.test.tsx"
fi
cd "$stage"
"$nsh" check
case "${1:-test}" in
  check) ;;
  unit) "$nsh" test ui/workbench.test.tsx "${@:2}" ;;
  test) "$nsh" test Routes.test.tsx "${@:2}" ;;
  native) "$nsh" test --target macos Routes.test.tsx "${@:2}" ;;
  perf) "$nsh" test --target macos --fps -v Routes.test.tsx "${@:2}" ;;
  *) exit 2 ;;
esac
