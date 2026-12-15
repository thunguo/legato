"""Exercise a packaged macOS worker without registering anything with launchd."""
import sys,subprocess,json,time,tempfile,plistlib
if sys.platform!="darwin" or not __debug__:
    raise SystemExit("Requires macOS and enabled assertions.")
from pathlib import Path
runtime=(Path(sys.argv[1])/'Contents/MacOS/legato-runtime').resolve()
with tempfile.TemporaryDirectory(prefix='sim-home-') as tmp:
    root=Path(tmp).resolve()
    env={'HOME':str(root),'PATH':'/usr/bin:/bin:/usr/sbin:/sbin','LANG':'en_US.UTF-8'}
    def cli(*args):
        return json.loads(subprocess.check_output([runtime,*args],env=env))
    def auto(a,**v):return cli('auto',json.dumps(dict(action=a,**v)))
    def wait(query):
        for _ in range(100):
            if query():return
            time.sleep(.20)
        raise AssertionError('wait condition')
    assert Path(cli('status')['home']).is_relative_to(root)
    assert not auto('list')['login']
    auto('login',on=True)
    path=root/'Library/LaunchAgents/com.legato.app.runtime.plist'
    subprocess.run(['/usr/bin/plutil','-lint',path],check=True)
    data=plistlib.loads(path.read_bytes())
    args=data['ProgramArguments']
    assert data['RunAtLoad'] and args==[str(runtime),'--home',cli('status')['home'],'serve']
    assert auto('list')['login']
    space=cli('desk',json.dumps(dict(action='createSpace',name='isolated')))['id']
    second=Path(cli('status')['home'])/'spaces'/space
    def other(on):return cli('--home',str(second),'auto',json.dumps(dict(action='login',on=on)))
    other(True)
    second_plist=path.parent/f'com.legato.app.runtime.{space}.plist'
    assert plistlib.loads(second_plist.read_bytes())['ProgramArguments']==[str(runtime),'--home',str(second),'serve']
    other(False)
    assert not second_plist.exists() and path.exists()
    def start():
        worker=subprocess.Popen(args,env=env,stdout=subprocess.DEVNULL)
        wait(lambda:cli('status')['worker'])
        return worker
    def stop(w):
        cli('stop')
        w.wait(timeout=8)
    watch=root/'project'
    watch.mkdir()
    graph=dict(title='check',nodes=[dict(id='q',kind='human',title='确认',deps=[],prompt='通过吗？')])
    spec=dict(name='changes',prompt='ask',trigger='files',harness='codex',access='read',cwd=str(watch),graph=graph)
    rule=auto('save',enabled=True,spec=spec)
    hist=lambda:auto('history',id=rule['id'])
    worker=start()
    try:
        for i in range(3):(watch/f'mark{i}').write_text('update')
        wait(lambda:hist() and hist()[0]['state']=='waiting')
        h=hist()
        assert len(h)==1 and len(set(p for c in h[0]['cause'] for p in c['paths']))==3
        assert cli('list')==[]
        stop(worker)
        worker=start()
        time.sleep(2.6)
        assert hist()==h
        r=h[0]
        flow=cli('flows',str(r['session']))['items'][0]
        cli('flow',json.dumps(dict(action='reply',session=r['session'],flow=r['flow'],rev=flow['rev'],run=1,node='q',text='通过',**{'pass':True})))
        wait(lambda:hist()[0]['state']=='done')
        assert len(auto('list')['notes'])==1 and cli('list')==[]
        stop(worker)
    finally:
        if worker.poll() is None:
            worker.terminate()
            worker.wait(timeout=5)
    auto('login',on=False)
    assert not path.exists() and not auto('list')['login']
    print('isolated login preferences, launch arguments, file trigger, offline workflow wait, restart, reply and result OK')
