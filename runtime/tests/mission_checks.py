"""Autonomous check path using a real local command and a synthetic completed lead."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time

from outcome_ui import create

def check(runtime, case):
    with tempfile.TemporaryDirectory(prefix="legato-mission-") as folder:
        root = Path(folder).resolve()
        repo, home = root/"sample", root/"db"
        env = dict(os.environ, LEGATO_HOME=str(home), CODEX_HOME=str(root/"codex"),
                   CLAUDE_CONFIG_DIR=str(root/"claude"), PYTHONDONTWRITEBYTECODE="1")
        cli = create(runtime, env, repo)
        script = repo/"test_login.py"
        if case != "empty":
            script.write_text("import unittest\nclass Login(unittest.TestCase):\n    def test_login(self):\n        self.assertEqual(1, 1)\n")
        policy = dict(continuous=True, background=True, command="python3 -m unittest", calls=1, rounds=2)
        turn = cli("send", 1, "claude", "Inspect login", "--access", "read", "--policy", json.dumps(policy))["turn"]
        with sqlite3.connect(home/"legato.sqlite3") as db:
            db.execute("UPDATE turns SET state='done' WHERE id=?", (turn,))
            db.execute("INSERT INTO messages(turn,role,body) VALUES(?,'assistant','ready')", (turn,))
            db.execute("UPDATE mission_steps SET claimed=1 WHERE turn=?", (turn,))
            db.execute("UPDATE missions SET doc=json_set(doc,'$.used',1,'$.calls',1)")
            assert not db.execute("SELECT * FROM turns WHERE state='queued'").fetchall()
        proc = subprocess.Popen([runtime,"once"], cwd=repo, env=env, stdout=subprocess.DEVNULL)
        try:
            deadline = time.monotonic()+20
            while not (requests := cli("inbox")):
                assert proc.poll() is None and time.monotonic() < deadline
                time.sleep(.1)
            if case == "changed":
                script.write_text("from pathlib import Path\nPath('unexpected').touch()\n")
            cli("answer", requests[0]["id"], "拒绝" if case=="denied" else "批准")
            assert proc.wait(timeout=25)==0
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)
        assert not (repo/"unexpected").exists()
        result=cli("mission",json.dumps(dict(action="list",session=1)))["runs"][0]
        print(case, result["state"], result["reason"])
        assert result["state"]==dict(passed="done",empty="blocked",changed="failed",denied="failed")[case], result
        assert (result["used"],result["calls"])==(2,1)
        if case=="passed":
            assert result["verified"] and result["check"]["ok"]
        if case=="empty":
            assert result["check"]["empty"]
        assert not cli("inbox")

if __name__=="__main__":
    for name in ["passed","empty","changed","denied"]:
        check(Path(sys.argv[1]).resolve(),name)
