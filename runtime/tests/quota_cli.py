"""Offline Claude SDK control channel regression. Pass the legato-runtime binary."""
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    cli = home / "claude"
    cli.write_text('''#!/usr/bin/python3
import json, os, sys
mode = os.environ["FIXTURE_MODE"]
if sys.argv[1:] == ["auth", "status", "--json"]:
    print(json.dumps(dict(loggedIn=mode != "logout"), indent=2))
    sys.exit(int(mode == "logout"))
for line in sys.stdin:
    msg = json.loads(line)
    assert msg["type"] == "control_request"  # No user prompt
    req = msg["request"]
    if req["subtype"] == "initialize":
        data = dict(models=[dict(value="sonnet", displayName="Sonnet")], commands=[], account={})
    else:
        assert req["subtype"] == "get_usage" and req["skip_behaviors"]
        data = dict(rate_limits_available=mode == "plan", private="not-for-storage",
                    rate_limits=dict(five_hour=dict(utilization=89), seven_day=dict(utilization=20),
                                     model_scoped=[dict(display_name="Opus", utilization=8)]))
    print(json.dumps(dict(type="control_response", response=dict(
        subtype="success", request_id=msg["request_id"], response=data))), flush=True)
''')
    cli.chmod(0o700)
    store = home / "db"
    env = dict(HOME=tmp, PATH="/usr/bin:/bin", LEGATO_CLAUDE=str(cli),
               LEGATO_NODE=shutil.which("node"), LEGATO_LOOPBACK_ONLY="1",
               LEGATO_BRIDGE=str(Path(__file__).resolve().parents[1] / "bridge/claude.mjs"))

    def probe(mode):
        command = [sys.argv[1], "--home", str(store), "hub", '{"action":"probe","id":"claude"}']
        cap = json.loads(subprocess.check_output(command, env=dict(env, FIXTURE_MODE=mode), timeout=25))
        with sqlite3.connect(store / "legato.sqlite3") as db:
            doc, = db.execute("SELECT doc FROM capabilities WHERE id='claude'").fetchone()
            assert "not-for-storage" not in doc and json.loads(doc) == cap
        return cap

    assert [q["remaining"] for q in probe("plan")["quota"]] == [11, 80, 92]
    missing = probe("unavailable")
    assert missing["state"] == "ready" and "quota" not in missing and missing["quotaNote"]
    assert probe("plan")["quota"][2]["group"] == "Opus"
    logged_out = probe("logout")
    assert logged_out["state"] == "login" and "quota" not in logged_out
    print("Claude SDK usage, unsupported plan and logout invalidation OK")
