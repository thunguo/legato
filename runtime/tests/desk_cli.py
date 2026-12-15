"""Native Shell offline integration. All files are inside a temporary test home."""
from pathlib import Path
import os, subprocess, json, sqlite3, sys, tempfile, uuid

here=Path(__file__).resolve().parent
root=here.parents[1]
with tempfile.TemporaryDirectory() as base:
    home=Path(base).resolve()
    binary=Path(sys.argv[1]).resolve()
    env=dict(os.environ,LEGATO_HOME=str(home/'store'),LEGATO_RUNTIME=str(binary))
    def run(op,*args):
        return json.loads(subprocess.check_output([binary,op,*[json.dumps(x) if isinstance(x,dict) else x for x in args]],env=env))
    for i,project in enumerate(['backend','frontend','sdk']):
        path=home/project
        (path/'src').mkdir(parents=True)
        (path/'src/config.ts').write_text('export type Profile = { name: string }\n')
        if i==0:
            run('new','升级用户接口',path)
        else:
            run('desk',dict(action='link',path=str(path),session=1))
    with sqlite3.connect(home/'store/legato.sqlite3') as db:
        db.execute("INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,'example','codex','接口升级时怎样保留旧客户端？','done')")
        db.executescript("INSERT INTO messages(turn,role,body) VALUES(1,'user','接口升级时怎样保留旧客户端？'),(1,'assistant','先保留 name，新增可选字段 displayName。完成两端迁移后再考虑移除旧字段。');")
    run('desk',dict(action='checkpoint',session=1,name='兼容接口定稿'))
    path=home/'backend/src/config.ts'
    path.write_text('export type Profile = { name: string; displayName?: string }\n')
    with sqlite3.connect(home/'store/legato.sqlite3') as db:
        db.execute("INSERT INTO versions(body) VALUES(?)",[path.read_text()])
        db.execute("INSERT INTO writes(root,path,prior,after,point) VALUES(?,'src/config.ts',1,2,1)",[str(home/'backend')])
    case=(here/'mac-desk.tsx.in').read_text().replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS','')))
    temp=root/('Fixture-'+uuid.uuid4().hex+'.test.tsx')
    try:
        temp.write_text(case)
        subprocess.run(['nsh','-v','test','--target','macos',temp.name],env=env,cwd=root,check=True)
    finally:
        temp.unlink(missing_ok=True)
    assert 'displayName' in path.read_text()
    info=run('desk',dict(action='info',session=2))
    assert len(info['projects'])==3 and len(info['places'])==2
    assert 'displayName' not in (Path(info['projects'][0])/'src/config.ts').read_text()
    assert len(run('show','2')['messages'])==2
    print('Desktop spaces and history OK')
