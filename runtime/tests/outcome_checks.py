"""Real local command, refusal, script change after approval and zero tests. No model calls."""
import os,sys,sqlite3,json,subprocess,time,tempfile
from pathlib import Path
from outcome_ui import create
rt=Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory(prefix='legato15-') as tmp:
 d=Path(tmp).resolve()
 env=dict(os.environ,LEGATO_HOME=str(d/'home'),CLAUDE_CONFIG_DIR=str(d/'claude'),CODEX_HOME=str(d/'codex'))
 proj=d/'demo'
 cli=create(rt,env,proj)
 db=sqlite3.connect(d/'home/legato.sqlite3')
 def act(op,**kwargs):
  return cli('outcome',json.dumps(dict(session=1,turn=1,action=op,**kwargs)))
 def view():return act('view')
 def until(f):
  until=time.monotonic()+20
  while time.monotonic()<until:
   r=f()
   if r:return r
   time.sleep(.12)
  raise RuntimeError('timeout')
 act('add',revision=0,title='Empty input returns False')
 it=view()['items'][0]['id']
 (proj/'test_login.py').write_text('import unittest\nfrom login import login\nclass T(unittest.TestCase):\n    def test_empty(self):\n        self.assertIs(login(""), False)\n')
 cases=['failed','passed','stale','unknown','unknown']
 if '--cargo' in sys.argv[2:]:
  cases.extend(['unknown','unknown','passed'])
 for i,expected in enumerate(cases):
  if i==1:(proj/'login.py').write_text((proj/'login.py').read_text().replace('True','False'))
  if i==4:(proj/'test_login.py').unlink()
  if i>=5:
   if i==5:
    (proj/'Cargo.toml').write_text('[package]\nname="legato_empty_check"\nversion="0.1.0"\nedition="2021"\n')
    (proj/'src').mkdir()
    (proj/'src/lib.rs').touch()
    subprocess.run(['cargo','generate-lockfile','--offline'],cwd=proj,check=True)
   (proj/'src/lib.rs').write_text(['pub fn no_cases() {}', '#[test] #[ignore] fn disabled() {}', '#[test] fn actual_test() {assert!(true)}'][i-5])
  act('check',item=it,revision=i+1,command='cargo test' if i>=5 else 'python3 -m unittest')
  proc=subprocess.Popen([rt,'serve'],cwd=proj,env=env,stdout=subprocess.DEVNULL)
  try:
   question=until(lambda:cli('inbox'))[0]
   assert question['session']==question['task']==1 and question['outcome']=='check'
   if i==2:(proj/'test_login.py').write_text('raise RuntimeError("old approval")')
   cli('answer',question['id'],json.dumps({'decision':"拒绝" if i==3 else "批准"},ensure_ascii=False))
   until(lambda: not db.execute("select 1 from turns where state in ('waiting','running','queued')").fetchone())
   j=view()['jobs'][-1]
   print(i,view()['items'][0]['status'],j['state'],str(j['test'])[:92],flush=True)
   assert view()['items'][0]['status']==expected
   if i>=4:
    assert j['test']['ok'] and j['test']['empty']==(expected=='unknown')
  finally:
   for q in cli('inbox'):cli('cancel',q['turn'])
   cli('stop')
   proc.wait(timeout=15)
