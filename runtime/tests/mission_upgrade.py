"""Open a 0.18.0 database with a pending delegation using the patch Runtime."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile

from outcome_ui import create

def test(old, new):
    with tempfile.TemporaryDirectory(prefix="legato-mission-upgrade-") as d:
        root = Path(d).resolve()
        repo, home = root/"repo", root/"data"
        env = dict(os.environ, LEGATO_HOME=str(home), CODEX_HOME=str(root/"codex"),
                   CLAUDE_CONFIG_DIR=str(root/"claude"))
        before = create(old, env, repo)
        before("mission", json.dumps(dict(action="record", session=1, topic="legacy", body="v1")))
        policy = dict(continuous=True, independent=True, background=True)
        turn = before("send",1,"claude","test","--access","read","--policy",json.dumps(policy))["turn"]
        with sqlite3.connect(home/"legato.sqlite3") as db:
            db.execute("UPDATE turns SET state='done' WHERE id=?", (turn,))
            db.execute("INSERT INTO messages(turn,role,body) VALUES(?,'assistant','ready')",(turn,))
            db.execute("UPDATE mission_steps SET claimed=1 WHERE turn=?", (turn,))
            db.execute("UPDATE missions SET doc=json_set(doc,'$.used',1,'$.calls',1)")
            assert not db.execute("SELECT * FROM turns WHERE state='queued'").fetchall()
        before("once")
        query = json.dumps(dict(session=1, action="list"))
        first = before("mission", query)["runs"][0]
        assert first["state"]=="ask"
        def call(action="list", **kwargs):
            result = subprocess.run([new,"mission",json.dumps(dict(session=1,action=action,**kwargs))],
                                    env=env,cwd=repo,capture_output=True,timeout=20)
            assert result.returncode==0, result.stderr
            return json.loads(result.stdout)
        upgraded = call()["runs"][0]
        assert upgraded["rev"]==first["rev"] and upgraded["state"]=="ask"
        assert [r["body"] for r in upgraded["shared"]]==["v1"]
        call("decline", id=upgraded["id"], rev=upgraded["rev"])
        assert call()["runs"][0]["state"]=="stopped"
        with sqlite3.connect(home/"legato.sqlite3") as db:
            assert db.execute("SELECT count(*) FROM turns").fetchone()==(2,)
            assert db.execute("PRAGMA user_version").fetchone()==(17,)
            assert db.execute("PRAGMA integrity_check").fetchone()==("ok",)
    print("0.18.0 -> 0.18.1 preserved revision, decision and pending delegation, no replay")

if __name__=="__main__":
    test(*[Path(a).resolve() for a in sys.argv[1:3]])
