"""Run the native mission surfaces against a disposable store. No worker turns."""
import json, os, sqlite3, subprocess, sys, tempfile, uuid
from pathlib import Path
from outcome_ui import create

def test():
    tests=Path(__file__).resolve().parent
    repo=tests.parents[1]
    with tempfile.TemporaryDirectory(prefix='legato18-') as tmp:
        base=Path(tmp).resolve()
        rt=Path(sys.argv[1]).resolve()
        home=base/'store'
        env=dict(os.environ, LEGATO_HOME=str(home),LEGATO_RUNTIME=str(rt),CODEX_HOME=str(base/'codex'),CLAUDE_CONFIG_DIR=str(base/'claude'))
        cli=create(rt,env,base/'repo')
        cli("mission",json.dumps(dict(action='record',session=1,topic="旧客户端",body="保留原来的登录返回值")))
        policy=dict(mode="suggest",continuous=True,independent=True,background=True)
        cli("send",1,"claude","检查登录模块，找另一位执行者审查。","--access","read","--policy",json.dumps(policy))
        with sqlite3.connect(home/'legato.sqlite3') as db:
            db.execute("UPDATE mission_steps SET claimed=1 WHERE turn=2")
            db.execute("UPDATE missions SET doc=json_set(doc,'$.used',1,'$.calls',1)")
            db.execute("update turns set state='done',started=created,ended=created+8 where id=2")
            db.execute("insert into messages(turn,role,body) values(2,'assistant','已核对登录逻辑。')")
            db.execute("insert into mandates(owner,goal,root,topic,body,source,quote,confidence,state) values(1,0,'','审查范围','复核登录模块',2,'检查登录模块','high','pending')")
            assert not db.execute("select * from turns where state='queued'").fetchall()
        cli('once')
        request=cli("mission",json.dumps(dict(action="list",session=1)))["runs"][0]
        assert request["state"]=="ask"
        queue="--queue" in sys.argv
        if queue:
            for op in ("approve","pause"):
                cli("mission",json.dumps(dict(action=op,id=request["id"],session=1,rev=request["rev"],target="codex")))
                request=cli("mission",json.dumps(dict(action="list",session=1)))["runs"][0]
            assert request["state"]=="paused" and request["turn"]==3
        ts=repo/('Fixture-'+uuid.uuid4().hex[:10]+'.test.tsx')
        try:
            source=(tests/('mac-mission-queue.tsx.in' if queue else 'mac-mission.tsx.in')).read_text().replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS','')))
            if '--compact' in sys.argv:
                source=source.replace('/* set viewport */','await app.setViewport(900,680);await app.wait(400);')
            ts.write_text(source)
            subprocess.run(['nsh','test','--target','macos',ts.name],cwd=repo,env=env,check=True,timeout=600)
        finally:
            ts.unlink(missing_ok=True)
        with sqlite3.connect(home/'legato.sqlite3') as db:
            if queue:
                assert db.execute("SELECT state,harness,started FROM turns WHERE id=3").fetchone()==("queued","codex",None)
                print("verified bound review remains queued, no worker dispatch")
                return
            assert db.execute("select count(*) from turns").fetchone()==(2,)
            assert db.execute("select state from missions").fetchone()==("stopped",)
            assert db.execute("select state from mandates where id=2").fetchone()==("active",)
        print("verified consent, inspector, inbox, no dispatch after refusal")

if __name__=="__main__":
    test()
