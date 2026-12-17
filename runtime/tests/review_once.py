"""Queue exactly one read-only cross-Harness review without starting a worker."""
import json
import os
from pathlib import Path
import sqlite3
import sys
import tempfile

from outcome_ui import create


def test(rt):
    with tempfile.TemporaryDirectory(prefix="legato-quick-review-") as tmp:
        base = Path(tmp).resolve()
        home = base / "store"
        env = dict(os.environ, LEGATO_HOME=str(home), CODEX_HOME=str(base/"codex"),
                   CLAUDE_CONFIG_DIR=str(base/"claude"))
        cli = create(rt, env, base/"demo")

        def call(action, **kwargs):
            return cli("outcome", json.dumps(dict(action=action, session=1, turn=1, **kwargs)))

        preview = call("view")
        assert not preview["jobs"]
        assert call("view")["doc"]["rev"] == preview["doc"]["rev"]
        profile = dict(preview["profile"], lead="codex",
                       team=[dict(harness="codex", role="兼容性、行为变化与测试缺口")])
        review = call("review", revision=preview["doc"]["rev"], profile=profile)
        assert len(review["turns"]) == 1
        updated = call("view")
        assert updated["profile"] == preview["profile"]
        assert len(updated["jobs"]) == 1
        job = updated["jobs"][0]
        assert job["kind"] == "review" and job["harness"] == "codex"
        assert job["state"] == "queued"
        with sqlite3.connect(home/"legato.sqlite3") as db:
            opts, prompt = db.execute(
                "SELECT settings, prompt FROM run_options r JOIN turns t ON t.id=r.turn WHERE t.id=?",
                (job["turn"],)).fetchone()
            assert json.loads(opts)["access"] == "read"
            assert "login.py" in prompt and "LEGACY-614" in prompt
            assert db.execute("SELECT count(*) FROM turns").fetchone() == (2,)
        print("PASS preview twice, one read-only Codex review of Claude edits, defaults unchanged, no worker")


if __name__ == "__main__":
    test(Path(sys.argv[1]).resolve())
