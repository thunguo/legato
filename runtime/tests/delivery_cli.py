"""0.19 delivery with real local commands and no model requests.

Default checks selective retry. --workflow covers a human graph node, --edges
checks named results, --deny tests partial refusal, --preview opens recovery
and --ui [--compact] exercises the project and outcome surfaces.
"""
import json, os, sqlite3, subprocess, sys, tempfile, time
from pathlib import Path
from outcome_ui import create

def check(runtime):
    with tempfile.TemporaryDirectory(prefix="lg-delivery-") as folder:
        root=Path(folder).resolve()
        repo, home=root/"repo",root/"home"
        env=dict(os.environ, LEGATO_HOME=str(home),CODEX_HOME=str(root/"codex"),
                 CLAUDE_CONFIG_DIR=str(root/"claude"),PYTHONDONTWRITEBYTECODE="1")
        cli=create(runtime,env,repo)
        def send(op,action,**v):
            return cli(op,json.dumps(dict(action=action,session=1,**v)))
        def status():
            return send("mission","list")["runs"][0]
        if "--workflow" in sys.argv:
            graph=dict(title="review",nodes=[dict(id="q",kind="human",title="Scope",deps=[],prompt="Ready?")])
            settings=dict(depth="deliver",background=True)
            saved=send("flow","save",graph=graph)
            (repo/"test_review.py").write_text("import unittest\nclass Review(unittest.TestCase):\n    def test_ready(self):self.assertTrue(True)\n")
            send("mission","saveProfile",root=str(repo),rev=0,lead="claude",
                 policy=dict(checks=[dict(line="python3 -m unittest -v",title="ready",case="test_ready")]))
            cli("flow",json.dumps(dict(saved,action="run",lead="claude",policy=settings)))
            worker=subprocess.Popen([runtime,"serve"],cwd=repo,env=env,stdout=subprocess.DEVNULL)
            try:
                def wait(fn):
                    for _ in range(200):
                        if fn():return
                        time.sleep(.12)
                    raise AssertionError(status())
                flow=lambda:cli("flows",1)["items"][0]
                wait(lambda:flow()["runs"][0].get("steps",{}).get("q",{}).get("state")=="human")
                send("flow","reply",flow=saved["flow"],rev=flow()["rev"],run=1,node="q",text="yes",**{"pass":True})
                wait(lambda:cli("inbox"))
                cli("answer",cli("inbox")[0]["id"],"批准")
                wait(lambda:status()["state"]!="working")
                m=status()
                assert m["state"]=="done",m
                result=send("outcome","view",turn=m["outcomeAnchor"])
                assert [i["status"] for i in result["items"]]==["passed"]
                assert m["policy"]["profileRev"]==1 and len(m["receipts"])==1
                assert not cli("inbox")
                print("PASS Workflow inherited project rules, human reply, single check and shared outcome")
            finally:
                if worker.poll() is None:
                    worker.terminate()
                    worker.wait(timeout=8)
            return
        send("goal","split",title="login",turns=[1])
        for rev,name in enumerate(["empty","legacy"]):
            send("outcome","add",turn=1,revision=rev,title=name)
        def items():
            return send("outcome","view",turn=1)["items"]
        (repo/"test_login.py").write_text("""import unittest
from login import login
class Contract(unittest.TestCase):
    def test_empty(self):self.assertFalse(login(None))
    def test_legacy(self):self.assertTrue(login("a"))
""")
        rules=[dict(line="python3 -m unittest -v",title="empty",case="test_empty"),
               dict(line="python3 -m unittest -v test_login.Contract.test_legacy",title="legacy",case="test_legacy",env="CI=true")]
        profile=send("mission","saveProfile",root=str(repo),lead="claude",rev=0,policy=dict(checks=rules,parallel=True,fixes=3))
        assert profile["saved"]["fixes"]==3
        edges = "--edges" in sys.argv
        if edges:
            # Bind two cases to the same real invocation. The first fails.
            links = [dict(anchor=1,item=i["id"],revision=i["rev"],title=i["title"],case="test_"+i["title"]) for i in items()]
            send("mission","saveProfile",root=str(repo),lead="claude",rev=1,policy=dict(
                checks=[dict(line=rules[0]["line"],bindings=[])],fixes=3))
        overrides = dict(checks=[dict(line=rules[0]["line"],bindings=links)]) if edges else {}
        turn=cli("send",1,"claude","login","--policy",json.dumps(dict(depth="deliver",background=True,profileRoot=str(repo),profileRev=2 if edges else 1,fixes=0,rounds=8 if edges else 6,**overrides)))["turn"]
        with sqlite3.connect(home/"legato.sqlite3") as db:
            db.execute("UPDATE turns SET state='done' WHERE id=?", (turn,))
            db.execute("INSERT INTO messages(turn,role,body) VALUES(?,'assistant','ready')",(turn,))
            db.execute("UPDATE mission_steps SET claimed=1 WHERE turn=?", (turn,))
            db.execute("UPDATE missions SET doc=json_set(doc,'$.used',1,'$.calls',1)")
            assert db.execute("SELECT count(*) FROM turns WHERE state='queued'").fetchone()==(0,)
        def native():
            import uuid
            repo_root=Path(__file__).resolve().parents[2]
            ts=repo_root/("Delivery-"+uuid.uuid4().hex[:10]+".test.tsx")
            try:
                script=Path(__file__).with_name("mac-delivery019.tsx.in").read_text().replace("SHOTS",json.dumps(os.environ.get("LEGATO_TEST_SHOTS","")))
                if "--preview" in sys.argv:
                    script=script[:script.index('await snap("DeliveryCard")')]+"""
                    await click("impact-preview");await wait("resume-confirm");await snap("Recovery");
                    await click("resume-checks");await wait("edit-check-1");await snap("RecoveryChecks");
                    """+script[script.index("}catch(e)"):]
                if "--compact" in sys.argv:
                    script=script.replace("/* compact */","await app.setViewport(900,680); await app.wait(420);")
                ts.write_text(script)
                subprocess.run(["nsh","test","--target","macos",ts.name],cwd=repo_root,env=dict(env,LEGATO_RUNTIME=str(runtime)),check=True,timeout=720)
            finally:
                ts.unlink(missing_ok=True)
        def once(refuse_first=False):
            assert not any(t["state"]=="queued" and not t["options"].get("check") for t in cli("show",1)["turns"])
            proc=subprocess.Popen([runtime,"once"],cwd=repo,env=env,stdout=subprocess.DEVNULL)
            answered=set()
            try:
                end=time.monotonic()+35
                while proc.poll() is None and time.monotonic()<end:
                    time.sleep(.1)
                    for request in cli("inbox"):
                        if request["id"] not in answered:
                            cli("answer", request["id"], "拒绝" if refuse_first and not answered else "批准")
                            answered.add(request["id"])
                assert proc.wait(timeout=2)==0
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)
            m=status()
            print(m["state"],m["reason"],m["used"],[i["status"] for i in items()],len(answered),flush=True)
            return m,len(answered)
        if "--deny" in sys.argv:
            m,count=once(refuse_first=True)
            assert count==2 and m["state"]=="blocked"
            assert m["receipts"][0]["skipped"] and m["receipts"][1]["ok"]
            assert [i["status"] for i in items()]==["open","passed"]
            print("PASS refused command skipped, independent receipt retained")
            return
        m,count=once()
        assert count==(1 if edges else 2) and m["state"]=="blocked",m
        assert [i["status"] for i in items()]==["failed","passed"],items()
        if "--preview" in sys.argv:
            native()
            assert status()["state"]=="blocked" and status()["used"]==2
            print("PASS preview impact and check settings without re-dispatch")
            return
        def recover(m,**changes):
            preview=send("mission","previewRecovery",id=m["id"],rev=m["rev"])
            send("mission","recover",id=m["id"],rev=m["rev"],confirm=True,basis=preview["basis"],**changes)
        if edges:
            (repo/"login.py").write_text("def login(token):return bool(token)\n")
            recover(m,checks=[dict(line=rules[0]["line"])])
            m,count=once()
            assert m["state"]=="blocked" and count==1 and m["check"]["ok"]
            assert [i["status"] for i in items()]==["stale","stale"]
            recover(m,checks=[dict(line=rules[0]["line"],title="empty",case="test_nonexistent")])
            m,count=once()
            assert m["state"]=="blocked" and count==1 and m["check"]["unmatched"]
            assert items()[0]["status"]=="unknown"
            recover(m,checks=[dict(line=rules[0]["line"],bindings=links)])
            m,count=once()
            assert m["state"]=="done" and count==1 and all(i["status"]=="passed" for i in items())
            print("PASS mixed results from one suite, unbound success, missing case, edited rules")
            return
        recover(m)
        m,count=once()
        assert count==1 and m["used"]==3
        (repo/"login.py").write_text("def login(token):return bool(token)\n")
        assert [i["status"] for i in items()]==["stale","stale"]
        recover(m)
        m,count=once()
        assert count==2 and m["state"]=="done",m
        assert [i["status"] for i in items()]==["passed","passed"]
        assert send("mission","profile")["saved"]["fixes"]==3
        if "--ui" in sys.argv:
            native()
            assert send("mission","profile")["saved"]["fixes"]==2
            assert status()["used"]==4
        print("PASS project rules, concurrent approval, selective retry, stale evidence, current acceptance")
if __name__=="__main__":
    check(Path(sys.argv[1]).resolve())

