"""Real Runtime, synthetic planner replies. Never launches a worker."""
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile

from outcome_ui import create


def test(binary):
    with tempfile.TemporaryDirectory(prefix="legato21-") as folder:
        root = Path(folder).resolve()
        repo, home = root/"workspace", root/"store"
        cli = create(binary, dict(os.environ, LEGATO_HOME=str(home)), repo)
        with sqlite3.connect(home/"legato.sqlite3") as db:
            def proposed(reply):
                args = dict(action="compose", harness="claude", cwd=str(repo),
                            text="每周五下午三点检查兼容性", model="synthetic-test",
                            team=["claude","codex"], mode="compare", access="full")
                turn = cli("auto", json.dumps(args))["turn"]
                query = json.dumps(dict(action="proposal", turn=turn))
                assert cli("auto",query)["state"]=="queued"
                sql = """SELECT t.prompt, s.cwd, r.settings, t.harness
                  FROM turns t JOIN sessions s ON s.id=t.session JOIN run_options r ON t.id=r.turn
                  JOIN auto_drafts a ON a.turn=t.id WHERE t.id=?"""
                prompt, path, opts, lead = db.execute(sql, (turn,)).fetchone()
                assert prompt.startswith("LEGATO_INTENT_V1") and "每周五" in prompt
                assert "LEGACY-614" not in prompt and str(repo) not in prompt
                assert Path(path).is_relative_to(home/"scratch") and lead=="claude"
                assert json.loads(opts)["access"]=="read" and json.loads(opts)["model"]=="synthetic-test"
                with db:
                    db.execute("UPDATE turns SET state='done' WHERE id=?", (turn,))
                    db.execute("INSERT INTO messages(turn,role,body) VALUES(?,'assistant',?)",
                               (turn,json.dumps(reply)))
                result = cli("auto", query)
                assert cli("auto",query)==result and result["state"]=="done"
                return result["draft"]

            rule=proposed(dict(kind="automation", trigger="weekly", time="15:00", day=5,
                               name="兼容性检查", prompt="发现问题请我决定是否修复",
                               team=["claude","codex"], harness="claude", mode="compare",
                               enabled=True, commands=["npm test"], access="scope", cwd="/"))
            spec=rule["spec"]
            assert spec["team"]==["claude","codex"] and (spec["day"],spec["time"])==(5,"15:00")
            assert spec["cwd"]==str(repo) and spec["access"]=="read" and spec["commands"]==[]
            assert "enabled" not in spec and not cli("auto",'{"action":"list"}')["rules"]
            assert proposed(dict(kind="memory",scope="session",body="a"))["scope"]=="session"
            assert proposed(dict(kind="instruction",scope="user",body="b"))["scope"]=="instruction"
            review=proposed(dict(kind="review",reviewer="codex",enabled=True,autoFix=True,approveCheck=True))
            assert set(review)=={"kind","reviewer","enabled"}
            graph=dict(title="检查",nodes=[dict(id="one",kind="read",title="检查",harness="codex",
                                               deps=[],prompt="检查文件")])
            shown=proposed(dict(kind="workflow",graph=graph))["graph"]
            assert shown["nodes"][0].pop("team",None) is None
            assert shown==graph
            assert len(cli("list"))==1 and len(cli("show",1)["turns"])==1
            for table in ["memories","workflows","auto_rules","auto_runs","reviews"]:
                assert db.execute("SELECT count(*) FROM "+table).fetchone()==(0,)
            print("PASS 5 scoped proposals, hidden read-only planner, repeatable previews, no work or grants applied")


if __name__=="__main__":
    test(Path(sys.argv[1]).resolve())
