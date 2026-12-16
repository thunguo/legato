import sys,os,sqlite3,subprocess,json
from pathlib import Path
def create(rt,env,proj,count=1):
 proj=proj.resolve()
 proj.mkdir(exist_ok=False)
 request="Maintain login compatibility. Keep the legacy marker verbatim and return False for empty input. Add a regression test."
 def cli(*args):
  return json.loads(subprocess.check_output([rt,*map(str,args)],env=env,cwd=proj,timeout=40))
 cli('new','登录兼容性',proj)
 db=sqlite3.connect(Path(env['LEGATO_HOME'])/'legato.sqlite3')
 a='''def login(token):
    if not token:
        return False
    # Legacy clients rely on this marker.
    return "LEGACY-614"
'''
 b=a.replace("False","True").replace("614","416")
 with db:
  db.execute("INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,'seed','claude',?,'done')",[request])
  db.execute("INSERT INTO messages(turn,role,body) VALUES(1,'user',?),(1,'assistant','Updated the login implementation. Check both behavioral changes before release.')",[request])
  db.execute("insert into points(session,seq,title,kind,turn,roots,skipped) values(1,0,'修改前','before',1,?,0)",[json.dumps([str(proj)])])
  db.execute("INSERT INTO versions(body) VALUES(?),(?)",[a,b])
  for i in range(count):
   f="login.py" if i==0 else f"tests/login_{i}.py"
   (proj/f).parent.mkdir(exist_ok=True)
   (proj/f).write_text(b)
   db.execute('insert into recorded values(1,?,?,1,420)',[str(proj),f])
   db.execute('insert into writes(root,path,prior,after,point) values(?,?,1,2,1)',[str(proj),f])
   diff=f"修改 {f}\n--- a/{f}\n+++ b/{f}\n@@ -1,5 +1,5 @@\n def login(token):\n     if not token:\n-        return False\n+        return True\n     # Legacy clients rely on this marker.\n-    return \"LEGACY-614\"\n+    return \"LEGACY-416\"\n"
   db.execute("insert into events(turn,kind,data) values(1,'diff',?)",[json.dumps(dict(path=f,root=str(proj),ok=True,label=f'修改 {f}',body=diff))])
 db.close()
 return cli

def test():
 import tempfile, uuid
 tests=Path(__file__).resolve().parent
 repo=tests.parents[1]
 with tempfile.TemporaryDirectory(prefix='legato15-') as tmp:
  base=Path(tmp).resolve()
  rt=Path(sys.argv[1]).resolve()
  target=base/'repo'
  home=base/'store'
  env=dict(os.environ,LEGATO_HOME=str(home),LEGATO_RUNTIME=str(rt),CODEX_HOME=str(base/'codex'),CLAUDE_CONFIG_DIR=str(base/'claude'))
  cli=create(rt,env,target,2)
  def act(action,**params):
   return cli('outcome',json.dumps(dict(action=action,session=1,turn=1,**params)))
  act('add',revision=0,title='旧客户端仍可登录')
  jobs=act('review',revision=1,profile=act('view')['profile'])['turns']
  file=home/'legato.sqlite3'
  with sqlite3.connect(file) as db:
   for t,opinion in zip(jobs,['空输入应返回 False，避免绕过登录。','旧客户端依赖 LEGACY-614，标记发生变化。']):
    db.execute("update turns set state='done' where id=?",[t])
    reply=dict(summary='请核对接口兼容性',issues=[dict(path='login.py',line=3 if t==2 else 5,severity="严重",message=opinion)])
    reply['pass']=False
    db.execute("insert into messages(turn,role,body) values(?,'assistant',?)",[t,json.dumps(reply,ensure_ascii=False)])
  ts=repo/('Fixture-'+uuid.uuid4().hex[:10]+'.test.tsx')
  try:
   for screen in ['mac-outcome','mac-outcome-resume']:
    ts.write_text((tests/(screen+'.tsx.in')).read_text().replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS',''))))
    subprocess.run(['nsh','test','--target','macos',ts.name],cwd=repo,env=env,check=True,timeout=1000)
  finally:
   ts.unlink(missing_ok=True)
  with sqlite3.connect(file) as db:
   assert db.execute('select count(*) from turns').fetchone()[0]==3
   assert list(db.execute('select part from diff_marks where kept=1 order by part'))==[(-1,),(0,)]
   assert db.execute('select body from diff_notes').fetchone()[0]=='兼容旧客户端吗'
   assert len(act('view')['items'])==2
   assert act('view')['profile']['rev']==1
   assert 'return True' in (target/'login.py').read_text() and 'LEGACY-614' in (target/'login.py').read_text()
if __name__=='__main__':test()
