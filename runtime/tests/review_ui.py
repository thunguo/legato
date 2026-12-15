"""Native macOS interaction tests use synthetic session and review records."""
from pathlib import Path
import threading, json, tempfile, os, sys, uuid, sqlite3, subprocess
here=Path(__file__).resolve().parent
binary=Path(sys.argv[1]).resolve()
root=here.parents[1]
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp).resolve()
    front=home/'Frontend'
    back=home/'Backend'
    for folder in [front,back]:folder.mkdir()
    source="export function displayName(user: Profile) {\n  const fallback = user.name;\n  return user.displayName;\n}\n"
    (front/'profile.ts').write_text(source)
    (back/'profile.ts').write_text('const server = 1\n')
    (front/'config.json').write_text('{\n  "compatibility": "legacy"\n}\n')
    env=dict(os.environ,LEGATO_HOME=str(home/'store'),LEGATO_RUNTIME=str(binary))
    def cli(k,*args):
        return json.loads(subprocess.check_output([binary,k,*[json.dumps(a) if isinstance(a,dict) else str(a) for a in args]],env=env))
    cli('new','保留旧客户端的用户名称',front)
    cli('new','接口兼容约定',back)
    cli('desk',{'action':'link','path':str(back),'session':1})
    with sqlite3.connect(home/'store/legato.sqlite3') as db:
        db.executescript("""
          INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,'t1','codex','更新用户名称的显示逻辑，继续兼容旧版接口。','done'),(2,'t2','claude','客户端还需要支持哪些字段？','done');
          INSERT INTO messages(turn,role,body) VALUES(1,'user','更新用户名称的显示逻辑，继续兼容旧版接口。'),(1,'assistant','已在 profile.ts 中优先使用 displayName。'),(2,'user','客户端还需要支持哪些字段？'),(2,'assistant','旧版客户端依赖 name 字段。请保留读取逻辑，直到完成迁移。');
        """)
        db.execute('insert into versions(body) values(?)',(source,))
        review=dict(id=1,owner=1,origin=1,revision=4,root=str(front),stage="review",state="decision",policy=dict(limit=3,developer="claude",reviewer="codex"),round=3,summary='当旧版用户没有 displayName 时，页面会显示空白。',reason='已达到修复轮次上限，仍有问题需要处理',test='npm test · 1 项未通过，23 项已通过',issues=[dict(path='profile.ts',version=1,line=3,message='当 displayName 不存在时，应回退到 name。')],log=[],changes=[dict(turn=1,patches=[dict(path='profile.ts',body='- return user.name;\n+ return user.displayName;')])])
        db.execute("insert into reviews(owner,origin,root,rev,state,doc) values(1,1,?,1,'decision',?)",(str(front),json.dumps(review)))
    f=root/('Fixture-'+uuid.uuid4().hex+'.test.tsx')
    marker=home/'draft-ready.png'
    stop=threading.Event()
    def external_edit():
        while not stop.wait(0.15):
            if marker.exists():
                (front/'config.json').write_text('{"compatibility":"external"}')
                return
    writer=threading.Thread(target=external_edit,daemon=True)
    writer.start()
    try:
        f.write_text((here/'mac-review.tsx.in').read_text().replace('MARKER',json.dumps(str(marker))).replace('SHOTS',json.dumps(os.getenv('LEGATO_TEST_SHOTS',''))))
        subprocess.run(['nsh','-v','test','--target','macos',f.name],cwd=root,env=env,check=True)
    finally:
        stop.set()
        writer.join()
        f.unlink(missing_ok=True)
    assert (front/'profile.ts').read_text()==source
    assert 'external' in (front/'config.json').read_text()
    with sqlite3.connect(home/'store/legato.sqlite3') as db:
        assert db.execute("select count(*) from turns").fetchone()[0]==2
        assert [json.loads(row[0])['kind'] for row in db.execute("select source from citations order by id")]==['session','file','answer']
    policy=cli('review',dict(action='policy',root=str(front)))
    assert policy['enabled'] and policy['command']=='npm test' and policy['limit']==2
    assert cli('review',dict(action='list',session=1))[0]['state']=='stopped'
    print('Desktop citations, review policy, decision, editor, drafts and find/replace OK')
