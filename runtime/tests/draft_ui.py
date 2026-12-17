"""Open two independent macOS hosts on a disposable draft. Never press Send."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import uuid


root = Path(__file__).resolve().parents[2]
binary = Path(sys.argv[1]).resolve()


def check_ui(env, body):
    case = root / f"Attachment-{uuid.uuid4().hex}.test.tsx"
    try:
        case.write_text("""
import {open,test,expect} from "nsh/test";
test("isolated attachment restore",async()=>{
  const app=await open("./App.tsx",{width:1200,height:800,platform:"macos"});
  await app.waitFor("id:composer");
""" + body + """
  await app.wait(600);
},35000);
""")
        subprocess.run(["nsh", "test", "--target", "macos", case.name],
                       cwd=root, env=env, check=True)
    finally:
        case.unlink(missing_ok=True)


def saved(store):
    with sqlite3.connect(store / "legato.sqlite3") as db:
        assert db.execute("SELECT count(*) FROM turns").fetchone()[0] == 0
        state = json.loads(db.execute("SELECT value FROM desk WHERE key='saveUI'").fetchone()[0])
        return state["draftBook"]["1"]


with tempfile.TemporaryDirectory(prefix="legato-attachment-") as tmp:
    base = Path(tmp).resolve()
    store = base / "store"
    env = dict(os.environ, LEGATO_HOME=str(store), LEGATO_RUNTIME=str(binary),
               CODEX_HOME=str(base / "codex"), CLAUDE_CONFIG_DIR=str(base / "claude"))
    subprocess.run([binary, "new", "附件草稿"], env=env, check=True, capture_output=True)
    note = base / "notes.txt"
    note.write_text("synthetic attachment")
    uris = [note.as_uri(), (base / "missing.txt").as_uri()]
    check_ui(env, """
  await app.waitFor("id:session-1");await app.press("id:session-1");
  await app.wait(300);await app.type("id:composer","保留草稿");
  await app.paste("id:composer",{uris:URIS});
  await app.waitFor("id:cite-notes.txt");await app.waitFor("id:retry-import-1");
  expect(app.enabled("id:send")).toBe(false);
""".replace("URIS", json.dumps(uris)))
    draft = saved(store)
    assert draft["text"] == "保留草稿"
    assert draft["files"][0]["text"] == "synthetic attachment"
    issue, = draft["issues"]
    assert issue["name"] == "missing.txt" and set(issue) == {"name", "id", "message"}
    assert str(base) not in json.dumps(issue, ensure_ascii=False)
    check_ui(env, """
  await app.waitFor("id:cite-notes.txt");
  await app.waitUntil(()=>app.texts().some(t=>t.includes("missing.txt")));
  expect(app.value("id:composer")).toBe("保留草稿");
  expect(app.enabled("id:send")).toBe(false);
  expect(app.shows("id:retry-import-1")).toBe(false);
  await app.press("跳过此附件");
""")
    assert not saved(store).get("issues")
    print("Draft restored across native launches. No turn dispatched.")
