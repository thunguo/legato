"""Exercise the composer in an isolated store with no inference or live turns."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import uuid

from outcome_ui import create


def test(rt):
    tests = Path(__file__).resolve().parent
    root = tests.parents[1]
    with tempfile.TemporaryDirectory(prefix="legato20-") as tmp:
        base = Path(tmp).resolve()
        repo, home = base/"LegatoDemo", base/"store"
        env = dict(os.environ, LEGATO_RUNTIME=str(rt), LEGATO_HOME=str(home),
                   CODEX_HOME=str(base/"codex"), CLAUDE_CONFIG_DIR=str(base/"claude"))
        cli = create(rt, env, repo)
        cli("mission", json.dumps(dict(action="saveProfile", session=1, root=str(repo),
                                       rev=0, lead="claude", policy=dict(checks=[], fixes=1))))
        ts = root/("Convergence"+uuid.uuid4().hex[:10]+".test.tsx")
        try:
            script = (tests/"mac-convergence.tsx.in").read_text()
            ts.write_text(script.replace("SHOTS", json.dumps(env.get("LEGATO_TEST_SHOTS", ""))))
            subprocess.run(["nsh","test","--target","macos",ts.name],cwd=root,env=env,check=True,timeout=600)
        finally:
            ts.unlink(missing_ok=True)
        with sqlite3.connect(home/"legato.sqlite3") as db:
            assert db.execute("SELECT count(*) FROM turns").fetchone()==(1,)
            assert db.execute("SELECT count(*) FROM missions").fetchone()==(0,)


if __name__=="__main__":
    test(Path(sys.argv[1]).resolve())
