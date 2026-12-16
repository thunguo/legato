"""Offline macOS queue → editable workflow. No harness should receive a turn."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

tests = Path(__file__).resolve().parent
root = tests.parents[1]
binary = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix="legato-queue-") as tmp:
    env = dict(os.environ, LEGATO_HOME=str(Path(tmp).resolve() / "data"),
               LEGATO_RUNTIME=str(binary), CODEX_HOME=tmp, CLAUDE_CONFIG_DIR=tmp)
    def run(*args):
        return json.loads(subprocess.check_output([binary, *args], env=env))

    run("new", "登录兼容性")
    run("send", "1", "claude", "实现登录兼容性", "--stage")
    run("send", "1", "codex", "检查原有逻辑", "--stage")
    case = root / f"QueueWindow-{uuid.uuid4().hex}.test.tsx"
    shots = os.environ.get("LEGATO_TEST_SHOTS", "")
    try:
        case.write_text((tests / "mac-continuity.tsx.in").read_text().replace("SHOTS", json.dumps(shots)))
        subprocess.run(["nsh", "test", "--target", "macos", case.name], cwd=root, env=env, check=True)
    finally:
        case.unlink(missing_ok=True)
    session = run("show", "1")
    assert not session["messages"] and not session["queue"]["entries"]
    assert session["tasks"]["items"][0]["status"] == "completed"
    assert all(t["options"]["moved"] and not t["dispatchOrder"] for t in session["turns"])
    flow, = run("flows", "1")["items"]
    assert not flow["runs"]
    nodes = flow["versions"][0]["nodes"]
    assert [n["id"] for n in nodes] == ["q2", "q1", "q3"]
    assert [n["deps"] for n in nodes] == [[], ["q2"], ["q1"]]
    assert nodes[0]["prompt"] == "审查原有登录逻辑"
    print("Queue, checklist, dependency order and exactly one idle draft OK")
