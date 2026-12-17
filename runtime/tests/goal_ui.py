"""Native task switch, saved draft, review selection and ambiguity; no model calls."""
import json, os, sqlite3, subprocess, sys, tempfile, uuid
from pathlib import Path
from outcome_ui import create

def test():
    tests=Path(__file__).resolve().parent
    repo=tests.parents[1]
    with tempfile.TemporaryDirectory(prefix='legato17-') as tmp:
        base=Path(tmp).resolve()
        rt=Path(sys.argv[1]).resolve()
        home=base/'store'
        env=dict(os.environ, LEGATO_HOME=str(home),LEGATO_RUNTIME=str(rt),CODEX_HOME=str(base/'codex'),CLAUDE_CONFIG_DIR=str(base/'claude'))
        cli=create(rt,env,base/'repo')
        def act(action,**kw):
            return cli('outcome',json.dumps(dict(action=action,session=1,turn=1,**kw)))
        act('add',revision=0,title='保持对旧客户端的兼容')
        for marker in ['旧客户端依赖 LEGACY-614，返回值已变更。','登录成功后应返回原有标记。']:
            doc=act('view')
            jobs=act('review',revision=doc['doc']['rev'],profile=doc['profile'])['turns']
            with sqlite3.connect(home/'legato.sqlite3') as db:
                for t,msg in zip(jobs,['空令牌应拒绝登录。',marker]):
                    reply={'pass':False,'summary':'核对登录','issues':[dict(path='login.py',line=5,message=msg,severity='严重')]}
                    db.execute("update turns set state='done' where id=?",[t])
                    db.execute("insert into messages(turn,role,body) values(?,'assistant',?)",[t,json.dumps(reply,ensure_ascii=False)])
        picks=cli("goal",json.dumps(dict(action="resolve",session=1,text="只修第二条")))
        assert len(picks)==2, picks
        ts=repo/('Fixture-'+uuid.uuid4().hex[:10]+'.test.tsx')
        try:
            for screen in ['mac-goal','mac-goal-resume']:
                ts.write_text((tests/(screen+'.tsx.in')).read_text().replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS',''))))
                subprocess.run(['nsh','test','--target','macos',ts.name],cwd=repo,env=env,check=True,timeout=900)
        finally:
            ts.unlink(missing_ok=True)
        with sqlite3.connect(home/'legato.sqlite3') as db:
            rows=db.execute('select id,prompt,state from turns where id>5 order by id').fetchall()
            assert len(rows)==3 and all(row[2]=='blocked' for row in rows), rows
            assert rows[0][1]=='只修第二条，保留旧接口',rows[0]
            assert db.execute("select json_extract(detail,'$.id') from relay where turn=?",[rows[0][0]]).fetchone()==('3-0',)
            assert rows[1][1].count("def login(token):")==1 and 'L1' in rows[1][1] and 'login.py' in rows[1][1] and 'LEGACY' not in rows[1][1], rows[1]
            assert rows[2][1]=='解释选中的两条意见',rows[2]
            detail=json.loads(db.execute('select detail from relay where turn=?',[rows[2][0]]).fetchone()[0])
            assert [detail["id"], *[item["id"] for item in detail["also"]]]==["4-0","5-0"],detail
            assert db.execute("select count(*) from outcome_jobs where turn=?",[rows[2][0]]).fetchone()==(0,)
            print("verified staged payloads: removed snapshot absent, explicit issue ID 3-0, one versioned line, two discussion targets 4-0/5-0, no execution")
        assert cli("goal",'{"action":"list","session":1}')["current"]==0

if __name__=="__main__":
    test()
