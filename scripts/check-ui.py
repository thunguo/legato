"""Check the production UI boundary without installing any dependencies."""
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
LIB = "nsh-longbridge"
manifest = json.loads((ROOT / "nsh.json").read_text())
gallery = json.loads((ROOT / "playground/nsh.json").read_text())
lock = json.loads((ROOT / "nsh.lock").read_text())
dependency = manifest["dependencies"][LIB]
if gallery["dependencies"][LIB] != dependency or not any(
    p["name"] == LIB and p.get("commit") == dependency["rev"] for p in lock["packages"]
):
    raise SystemExit("Align the app, gallery and lockfile on one Longbridge revision")

# These hosts need pointer capture or keyboard handlers unavailable on Button.
gesture_hosts = {
    "graphCanvas.tsx": ["pan.panHandlers"],
    "graphCanvasV2.tsx": ["pan.panHandlers"],
    "workflow.tsx": ["pan.panHandlers"],
    "navigation.tsx": ["...drag"],
    "references.tsx": ["...drag", 'testID={"cite-"'],
}
# Dedicated native engines provided by nsh/base rather than nsh-longbridge.
engines = {
    "Editor", "DiffView", "TextView", "Terminal",
    "RichEditor", "RichEditorPlugin", "StarterKit",
    "createRichEditor", "defineExtension", "replaceSuggestion", "setTextSelection", "suggestion",
}
# Brand illustrations and custom Canvas data visualizations may read paired
# light/dark swatches from ui/brandPalette.ts. General screens and controls must
# stay strictly on semantic tokens from ui/theme.json.
brand_palette_hosts = {"agentScore.tsx", "agentChecks.tsx"}
errors = []
inventory = (ROOT / "docs/design/components.md").read_text()
listed = set(re.findall(r"^## \[([^]]+\.tsx)\]", inventory, re.M))
for path in sorted([ROOT / "App.tsx", *(ROOT / "ui").glob("*.tsx"), *(ROOT / "playground").glob("*.tsx")]):
    if path.name.endswith(".test.tsx") or path.name in {"checks.tsx", "capture.tsx", "routes.tsx"}:
        continue
    source = path.read_text()
    relative = path.relative_to(ROOT).as_posix()
    if relative not in listed:
        errors.append(f"{relative} missing from docs/design/components.md")
    listed.discard(relative)
    for name in re.findall(r"(?:function |const )([A-Z]\w*)\s*(?:\(|=\s*\()", source):
        if f"[{name}](../../{relative}#L" not in inventory and f".{name}](../../{relative}#L" not in inventory:
            errors.append(f"{relative}: review {name} and add it to the component inventory")
    for match in re.finditer(r'import\s*\{([^{}]*)\}\s*from\s*["\']nsh/base["\']', source):
        for part in match[1].split(","):
            name = part.strip().split(" as ")[0]
            if name not in engines and not name.startswith("type "):
                errors.append(f"{path.name} uses {name} from nsh/base")
    for number, line in enumerate(source.splitlines(), 1):
        if re.search(r'(?:linear|radial)-gradient\(|["\']#[0-9a-fA-F]{6,8}["\']|from "./designme"', line):
            errors.append(f"{path.name}:{number} use a semantic theme token")
        if re.search(r'from\s+["\']\./brandPalette["\']', line) and path.name not in brand_palette_hosts:
            errors.append(f"{path.name}:{number} brandPalette is reserved for brand Canvas visualizations")
        if 'role="button"' in line and not any(k in line for k in gesture_hosts.get(path.name, [])):
            errors.append(f"{path.name}:{number} use Longbridge Button")
for stale in sorted(listed):
    errors.append(f"{stale} no longer in UI source tree")
if errors:
    raise SystemExit("\n".join(errors))
print("Longbridge UI checks passed")
