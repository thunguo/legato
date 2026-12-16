"""Compare two packaged runtimes against synthetic 0.14.1 data on macOS.

No worker starts. The history comparison enqueues review jobs in a disposable
database without running them. The separate queue migration checks staged
messages and never calls the scheduler.
"""
import json
import os
import resource
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from outcome_ui import create

if sys.platform != "darwin" or not __debug__ or len(sys.argv) != 3:
    raise SystemExit("Run on macOS with paths to the 0.14.1 and 0.15.1 executables")
old, new = (Path(v).resolve(strict=True) for v in sys.argv[1:])

with tempfile.TemporaryDirectory(prefix='legato-staged-') as tmp:
    folder=Path(tmp)/'data'
    def call(program,*args):
        return json.loads(subprocess.check_output([program,'--home',folder,*args]))
    call(old, 'new','isolated draft')
    call(old,'send','1','codex','review','--stage','--effort','high')
    call(old,'send','1','claude','code','--stage')
    def snapshot():return call(old,'show','1')
    call(old,'continuity', json.dumps(dict(session=1,turn=2,action='before',token=snapshot()['queue']['token'])))
    call(old,'continuity',json.dumps(dict(session=1,revision=0,action='add',title='V1')))
    call(old,'continuity',json.dumps(dict(session=1,revision=0,action='policy',mode='suggest',target='codex')))
    old_state=snapshot()
    latest=call(new,'show','1')
    for field in ['tasks','queue','turns','policy','messages']:
        assert old_state[field]==latest[field],field
    assert [t['turn'] for t in latest['queue']['entries']]==[2,1]
    assert all(t['options']['staged'] for t in latest['turns'])
    assert len(list(folder.glob('before-v015-*.sqlite3')))==1
    with sqlite3.connect(folder/'legato.sqlite3') as db:
        assert db.execute('pragma user_version').fetchone()[0]==15
        assert db.execute('pragma integrity_check').fetchone()[0]=='ok'
        assert db.execute('pragma foreign_key_check').fetchall()==[]
    print('0.14.1 -> 0.15.1: backup checked, ordered staged instructions, effort, checklist and policy preserved, no dispatch')

with tempfile.TemporaryDirectory(prefix='legato-compare-') as tmp:
    base=Path(tmp)
    env=dict(os.environ,LEGATO_HOME=str(base/'home'))
    proj=base/'repo'
    create(old,env,proj,300)
    dbpath=base/'home/legato.sqlite3'
    db=sqlite3.connect(dbpath)
    with db:
        for i in range(2,1001):
            db.execute("insert into turns(session,client_key,harness,prompt,state) values(1,?,'codex',?,'done')",[str(i),'compatibility test '+str(i)])
            db.execute("insert into messages(turn,role,body) values(?,'user',?),(?,'assistant',?)",[i,'login compatibility '+str(i),i,'# test\n'+('repeat ' * 40)])
    db.close()
    def run(program,*args):
        return json.loads(subprocess.check_output([program,*map(str,args)],env=env,cwd=proj,timeout=90))
    def take(label,program,*args):
        times=[];cpu=[]
        for i in range(3):
            prev=resource.getrusage(resource.RUSAGE_CHILDREN)
            t=time.perf_counter();v=run(program,*args);times.append((time.perf_counter()-t)*1000)
            end=resource.getrusage(resource.RUSAGE_CHILDREN)
            cpu.append((end.ru_stime+end.ru_utime-prev.ru_stime-prev.ru_utime)*1000)
        print(label,round(statistics.median(times),1),'ms',round(statistics.median(cpu),1),'ms CPU',len(json.dumps(v,ensure_ascii=False).encode()),"payload bytes",flush=True)
        return v
    def op(a,**kw):return json.dumps(dict(action=a,session=1,turn=1,**kw))
    print('original db bytes',dbpath.stat().st_size)
    oldshow=take('old show',old,'show',1)
    oldd=take('old restore preview',old,'changes',op('preview'))
    assert len(oldd['files'])==300
    run(new,'show',1)
    newshow=take('new show',new,'show',1)
    assert oldshow['messages']==newshow['messages'] and oldshow['turns']==newshow['turns']
    rows=take('index',new,'changes',op('index',scope='session'))
    assert len(rows['entries'])==300
    take('new file',new,'changes',op('file',written=1,path='login.py'))
    take('next file',new,'changes',op('file',written=2,path='tests/login_1.py'))
    run(new,'outcome',op('add',revision=0,title="check"))
    it=run(new,'outcome',op('view'))['items'][0]['id']
    run(new,'outcome',op('sign',revision=1,item=it,note='fixture'))
    v=take('summary',new,'outcome',op('summary'))
    assert v['manual']==1
    view=run(new,'outcome',op('view'))
    jobs=run(new,'outcome',op('review',revision=view['doc']['rev'],profile=view['profile']))['turns']
    assert len(jobs)==2
    assert take('summary + 2 queued',new,'outcome',op('summary'))['active']==2
    (proj/'login.py').write_text('externally modified')
    assert run(new,'outcome',op('summary'))['expired']==1
    assert len(list(dbpath.parent.glob('before-v015-*.sqlite3')))==1
    print('migrated db with two queued reviews',dbpath.stat().st_size)
    print('max child rss bytes',resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss)
