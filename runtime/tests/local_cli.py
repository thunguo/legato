"""macOS only. Actual Codex + Claude SDK, simulated model responses, no user account."""
import json, os, shutil, sys, subprocess, tempfile, time, signal
from pathlib import Path
from fixture import fixture, marks, check, claude_env, codex_args, encode

if sys.platform != 'darwin' or not __debug__:
    raise SystemExit('Requires macOS sandbox-exec and enabled assertions.')
binary = str(Path(sys.argv[1]).resolve())
root = Path(__file__).resolve().parents[1]
srv = fixture()
port = srv.server_port
home = Path(tempfile.mkdtemp(prefix="legato-e2e-")).resolve()
for name in ('.codex','.claude','workspace','tmp'):
    (home/name).mkdir()
(home/'.codex/config.toml').write_text('\n'.join(codex_args(port)[1:-1:2])+'\n')
env = dict(PATH='/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin', HOME=str(home),
           LEGATO_HOME=str(home/'runtime'), TMPDIR=str(home/'tmp')+'/',
           CODEX_HOME=str(home/'.codex'), CLAUDE_CONFIG_DIR=str(home/'.claude'),
           LEGATO_BRIDGE=str(root/'bridge/claude.mjs'), LANG='en_US.UTF-8',
           NO_PROXY='127.0.0.1,localhost',no_proxy='127.0.0.1,localhost',
           CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',DISABLE_AUTOUPDATER='1',
           DISABLE_TELEMETRY='1',**claude_env(port))
for cmd in ('codex','claude','node'):
    key='LEGATO_'+cmd.upper()
    env[key]=os.environ.get(key) or shutil.which(cmd)
    assert env[key],cmd+' missing'
policy = ('(version 1)(allow default)(deny network*)'
          f'(allow network-outbound (remote tcp "localhost:{port}"))'
          '(deny file-write* (subpath "/Users"))'
          f'(allow file-write* (subpath {json.dumps(str(home))}))'
          '(deny process-exec (literal "/usr/bin/security"))'
          f'(deny file-read* (subpath {json.dumps(str(Path.home()/"Library/Keychains"))}))')
base = ['/usr/bin/sandbox-exec','-p',policy,binary]
options = {'cwd':home/'workspace','env':env,'text':True,'stdout':subprocess.PIPE,'stderr':subprocess.PIPE}

def cli(*args, fail=False):
    r=subprocess.run(base+list(map(str,args)),timeout=40,**options)
    assert bool(r.returncode)==fail, (args[:2],r.stderr[:320])
    return json.loads(r.stderr if fail else r.stdout)

def wait_for(fn):
    end=time.monotonic()+20
    while time.monotonic()<end:
        value=fn()
        if value:return value
        time.sleep(.15)
    raise TimeoutError('runtime timeout: '+str(cli('list')))

def outcomes():
    """Two real adapters, local simulated responses, a real gated edit and test."""
    if Path(binary).parent.name=='MacOS':
        env.pop('LEGATO_BRIDGE',None)
    project=home/'workspace'
    source=project/'login.py'
    source.write_text('def login(token):\n    return False\n')
    (project/'test_login.py').write_text('import unittest,login\nclass Test(unittest.TestCase):\n    def test_empty(self):self.assertIs(login.login(""),False)\n')
    sid=cli('new','登录兼容性',project)['session']
    def act(action,**extra):
        return cli('outcome',encode(dict(session=sid,turn=1,action=action,**extra)))
    def view():
        return act('view')
    def perform(action,**extra):
        return act(action,revision=view()['doc']['rev'],**extra)
    def done(kind,count=1):
        def complete():
            jobs=[j for j in view()['jobs'] if j['kind']==kind]
            if len(jobs)<count or any(j['state'] in ['running','queued','waiting','blocked'] for j in jobs):
                return None
            assert all(j['state']=='done' for j in jobs),[(j['turn'],j.get('error')) for j in jobs]
            return jobs
        return wait_for(complete)
    def approve(kind):
        q=wait_for(lambda:cli('inbox'))[0]
        assert q['session']==sid and q['fields'][0]['kind']==kind,(q['session'],q['fields'][0]['kind'])
        cli('answer',q['id'],'批准')
    worker=subprocess.Popen(base+['serve'],start_new_session=True,**options)
    try:
        srv.tool=('mcp__legato__legato_edit',dict(path='login.py',old='return False',new='return True'))
        cli('send',sid,'claude','兼容旧客户端，空输入要拒绝','--access','ask')
        approve('write')
        wait_for(lambda:cli('show',sid)['turns'][0]['state']=='done')
        assert 'return True' in source.read_text()
        srv.tool=None
        srv.answers={'claude':encode(dict(criteria=['空输入返回 False']))}
        perform('extract',harness='claude')
        suggestion=done('extract')[0]
        perform('add',title=suggestion['suggestions'][0],source=suggestion['turn'])
        item=view()['items'][0]['id']
        def report(*issues):
            return encode({'pass':not issues,'summary':'checked','issues':[dict(path='login.py',line=2,message=m) for m in issues]})
        srv.answers={'codex':report('Keep marker A-134','Correct empty input F-231'),'claude':report('Change marker B-917')}
        begin=len(srv.requests)
        perform('review',profile=view()['profile'])
        a,b=done('review',2)
        for harness in ('codex','claude'):
            material=encode([m for h,m in srv.requests[begin:] if h==harness])
            assert '空输入返回 False' in material and 'return True' in material,harness
        assert a['point']==b['point'] and not a['stale'] and not b['stale']
        srv.answers={'codex':'分歧 · 保留或调整标记，交用户判断。'}
        perform('merge',batch=a['batch'])
        assert '分歧' in done('merge')[0]['reply']
        assert all(v in encode(srv.requests[-1]) for v in ('A-134','F-231','B-917'))
        srv.tool=('legato_edit',dict(path='login.py',old='return True',new='return False'))
        srv.answers={'codex':'已修复'}
        begin=len(srv.requests)
        perform('fix',issues=[a['issues'][1]['id']],harness='codex')
        approve('write')
        done('fix')
        sent=encode(srv.requests[begin:])
        assert 'F-231' in sent and 'B-917' not in sent and 'A-134' not in sent
        assert 'return False' in source.read_text()
        srv.tool=None
        perform('check',item=item,command='python3 -m unittest')
        approve('command')
        done('check')
        assert view()['items'][0]['status']=='passed'
        srv.answers={'codex':report(),'claude':report()}
        perform('review',profile=view()['profile'])
        done('review',4)
        result=act('summary')
        assert result['passed']==1 and not result['issues'] and not result['incomplete'],result
        source.write_text(source.read_text()+'# manual change\n')
        assert act('summary')['expired']==1
        print('SDK and CLI on loopback, two reviewers, selected issue only, approval, actual unittest, re-review and stale evidence OK')
    finally:
        if worker.poll() is None:
            cli('stop')
            worker.wait(timeout=12)

def continuous():
    srv.continuous=True
    if Path(binary).parent.name=='MacOS':
        env.pop("LEGATO_BRIDGE",None)
    file=home/'workspace/compat.ts'
    file.write_text('function first(items) {\n  return items[0];\n}\n')
    (file.parent/'test_regression.py').write_text("import unittest, pathlib\nclass Test(unittest.TestCase):\n    def test_first(self):self.assertNotIn('items[1]',pathlib.Path('compat.ts').read_text())\n")
    sid=cli('new','审查回归',file.parent)['session']
    spec=dict(enabled=True,rev=0,developer="claude",reviewer="codex",limit=3,command="python3 -m unittest",approveCheck=False)
    cli('review',encode(dict(action='save',root=str(file.parent),policy=spec)))
    worker=subprocess.Popen(base+['serve'],start_new_session=True,**options)
    try:
        cli('send',sid,'claude','修改首项','--access','auto')
        def record():
            rs=cli('review',encode(dict(action='list',session=sid)))
            return rs[0] if rs else {}
        def ask():
            r=record()
            if r.get('state')=='decision':
                t=r["log"][-1]["turn"] if r.get("log") else 1
                raise AssertionError((r["reason"],str(r.get('log',[]))[-640:],str(cli('events',t))[-1000:]))
            qs=cli('inbox')
            return qs[0] if qs else None
        q=wait_for(ask)
        assert q['fields'][0]['kind']=='command'
        cli('answer',q['id'],'批准')
        q=wait_for(ask)
        assert q['fields'][0]['kind']=='write' and q['session']==sid,q
        assert 'return items[1];' in file.read_text()
        cli('answer',q['id'],'批准')
        q=wait_for(ask)
        assert q['fields'][0]['kind']=='command'
        cli('answer',q['id'],'批准')
        wait_for(lambda:record().get('state') in ['decision','passed'])
        r=record()
        assert r['state']=='passed',(r.get("reason"),str(r["log"])[-1100:])
        assert not r['log'][0]['check']['ok'] and r['log'][3]['check']['ok']
        assert [s['stage'] for s in r['log']]==['check','review','fix','check','review']
        assert 'return items.at(0);' in file.read_text()
        assert len(cli('list'))==1 and not cli('inbox')
        assert '复核通过' in encode(cli('show',sid)['messages'])
        print('Continuous review: Claude edit, test, Codex review, approval, repair, recheck, notification OK')
    finally:
        if worker.poll() is None:
            cli('stop')
            try:worker.wait(timeout=6)
            except subprocess.TimeoutExpired:
                os.killpg(worker.pid,signal.SIGTERM)
                worker.wait(timeout=5)

def command_fixture(project):
    # Count real test executions. Newer unittest versions reject empty suites.
    (project/'test_task.py').write_text(
        'import unittest\nfrom pathlib import Path\nclass Check(unittest.TestCase):\n'
        '    def test_run(self):\n        with Path("runs.txt").open("a") as f: f.write("X")\n')


def desktop():
    """Exercise the real macOS window against an isolated, loopback-only worker."""
    from uuid import uuid4
    import shlex
    marker="Fixture-"+uuid4().hex[:10]
    steer="--steer-ui" in sys.argv
    daily='--daily-ui' in sys.argv
    team='--team-ui' in sys.argv
    flow='--flow-ui' in sys.argv
    memory='--memory-ui' in sys.argv
    intent='--intent-ui' in sys.argv
    auto='--auto-ui' in sys.argv or intent
    command='--command-ui' in sys.argv
    retry='--retry-ui' in sys.argv
    rescue="--rescue-ui" in sys.argv
    project=rescue or retry or command or daily or '--project-ui' in sys.argv or team or flow or memory or auto
    file=home/'workspace/compat.ts'
    if project:file.write_text('export function first<T>(items: T[]): T | undefined {\n  return items[0];\n}\n')
    session=cli('new',marker,*([home/'workspace'] if project else []))['session']
    assert session==1
    if rescue:
        cli('continuity',encode(dict(session=1,action='policy',mode='suggest',target='codex',revision=0)))
        srv.failure=(403,'用户额度不足')
        cli('send',1,'claude','检查登录模块的兼容性')
        cli('send',1,'codex','根据审查意见修改','--queue')
        assert cli('once')['turns'][0]['state']=='failed'
        srv.failure=None
    if auto:
        (file.parent/'docs').mkdir()
        for name,trigger in [('跟进接口变更','git'),('整理发布记录','manual')]:
            if trigger=='git':
                subprocess.run(['git','init','-q',str(file.parent)],check=True,env=env)
            spec=dict(name=name,access='read',trigger=trigger,harness='claude',prompt='只读核对接口',cwd=str(file.parent))
            cli('auto',encode(dict(action='save',enabled=trigger=='git',spec=spec)))
    if memory:
        (file.parent/'AGENTS.md').write_text('保留公开接口。')
        cli('memory',encode(dict(action='add',session=1,scope='instruction',body='新接口需要兼容 v1 客户端。')))
    assert shutil.which('nsh'),"nsh is required"
    # Let the UI start the worker on first send. The executable it sees can
    # only start the isolated worker using the synthetic credentials above.
    launcher=home/'test-worker'
    tool_env=env.copy()
    if Path(binary).parent.name=='MacOS':
        tool_env.pop('LEGATO_BRIDGE')
    args=['/usr/bin/env','-i',*[k+'='+v for k,v in tool_env.items()],*base,'serve']
    launcher.write_text('#!/bin/sh\nexec '+shlex.join(args)+'\n')
    launcher.chmod(0o700)
    tmp=root.parent/(marker+'.test.tsx')
    try:
        assert not cli('status')['worker']
        case=(root/('tests/mac-auto.tsx.in' if auto else 'tests/mac-memory.tsx.in' if memory else 'tests/mac-flow.tsx.in' if flow else 'tests/mac-team.tsx.in' if team else 'tests/mac-project.tsx.in' if project else 'tests/mac-session.tsx.in')).read_text().replace('MARKER',marker)
        case=case.replace('RETRY_FLOW',json.dumps(retry))
        if command:
            case=(root/'tests/mac-command.tsx.in').read_text().replace('MARKER',marker)
        if steer:
            case=(root/'tests/mac-steer.tsx.in').read_text().replace('MARKER',marker).replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS','')))
        if daily:
            import base64
            picture=home/'fixture.png'
            picture.write_bytes(base64.b64decode('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='))
            note=home/'note.txt'
            note.write_text('只读合成输入')
            second=home/'workspace/note.txt'
            second.write_text('同名文件内容')
            shots=json.dumps(os.environ.get('LEGATO_TEST_SHOTS',''))
            def daily_case(name):
                return (root/('tests/mac-'+name+'.tsx.in')).read_text().replace('MARKER',marker).replace('SHOTS',shots).replace('PICTURE',json.dumps(str(picture))).replace('TEXTFILE',json.dumps(note.as_uri())).replace('DUPLICATE',json.dumps(second.as_uri()))
            case=daily_case('daily')
        if rescue:
            case=(root/'tests/mac-rescue.tsx.in').read_text().replace('MARKER',marker).replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS','')))
        if os.environ.get('LEGATO_TEST_SHOTS'):
            for tag in ('RULE','GRANT','AUTOLIST','AUTOHISTORY','NOTICES','PERSONAL','MEMPROJECT','INSPECTOR','RECEIPT','CONFIRM','GRAPH','STEP','IMPACT','DECIDE','FINISH','TIME','SESSION','INBOX','PATCH','APPROVAL','COMMAND','SAVED','RESTORE','REVIEW','ACCESS','NARROW','MULTI','GROUPED','COMPARE','DIFF','MERGE','LONG','INVITE','TALK'):
                name=str(Path(os.environ['LEGATO_TEST_SHOTS']).resolve()/(tag+'.png'))
                case=case.replace('// '+tag+'SHOT','await app.screenshot('+json.dumps(name)+');')
        if intent:
            case=(root/'tests/mac-intent.tsx.in').read_text().replace('MARKER',marker).replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS','')))
        tmp.write_text(case)
        srv.tool=('request_user_input',{'questions':[{'id':'choice','header':'兼容性','question':'保留哪个版本？','options':[
            {'label':'v1','description':'保留旧版'},{'label':'v2','description':'升级'}]}]})
        # Offer a tool only to Codex's last (plan mode) request.
        srv.guard_prompt='第四轮'
        if project:
            srv.fix=True
            srv.guard_prompt='让空数组'
            srv.tool=('mcp__legato__legato_edit',{'path':'compat.ts','old':'return items[0];','new':'if (items.length === 0) return undefined;\n  return items[0];'})
        if command:
            command_fixture(file.parent)
            srv.fix=False
            srv.guard_prompt='运行项目测试'
            srv.tool=('legato_run',dict(command='python3 -m unittest'))
        if team:
            srv.fix=False;srv.team=True;srv.tool=None;srv.guard_prompt=''
        if flow:
            srv.fix=False;srv.flow=True;srv.tool=None;srv.guard_prompt=''
        if memory:
            srv.fix=False;srv.memory=True;srv.tool=None;srv.guard_prompt=""
        if auto:
            srv.fix=False;srv.auto=True;srv.tool=None;srv.guard_prompt=''
        if steer:
            import threading
            srv.delay=True
            def release_after_steer():
                if srv.started.wait(20):
                    time.sleep(5)
                srv.release.set()
            threading.Thread(target=release_after_steer,daemon=True).start()
        if rescue:
            srv.fix=False;srv.tool=None
        child_env=dict(os.environ, LEGATO_HOME=env['LEGATO_HOME'], LEGATO_RUNTIME=str(launcher))
        child_env.update({k:env[k] for k in ('LEGATO_NODE','LEGATO_CLAUDE','LEGATO_CODEX','LEGATO_BRIDGE')})
        run=subprocess.run(['nsh','-v','test','--target','macos',tmp.name],cwd=root.parent,env=child_env)
        if rescue:
            assert run.returncode==0
            wait_for(lambda:cli('show',1)['turns'][2]['state']=='done')
            turns=cli('show',1)['turns']
            assert len(turns)==3 and turns[1]['state']=='blocked'
            assert turns[0]['recovery']['successor']==3 and turns[2]['harness']=='codex'
            assert '只读核对现有代码' in turns[2]['prompt']
            print("Desktop inbox handoff once, successor blocked OK",flush=True)
            return
        if steer:
            assert run.returncode==0
            show=cli('show',2)
            assert len(show['turns'])==1 and show['turns'][0]['state']=='done'
            assert [g['state'] for g in show['guidance']]==['accepted']
            assert [m['role'] for m in show['messages']]==['user','guidance','assistant']
            print("Live steering in one native turn OK")
            return
        if daily:
            assert run.returncode==0
            assert cli('show',1)['kept']==[1]
            revision=cli('show',2)['turns'][0]
            assert revision['options']['access']=='read' and revision['plan_mode']==1,revision
            assert [m['body'] for m in cli('show',1)['messages'] if m['role']=='user']==['核对合成数据']
            assert [m['body'] for m in cli('show',2)['messages'] if m['role']=='user']==['改为核对第二版']
            import sqlite3
            def saved_images():
                with sqlite3.connect(home/'runtime/legato.sqlite3') as db:
                    return db.execute("SELECT id FROM media").fetchall()
            assert len(saved_images())==1, "missing draft or abandoned imports"
            tmp.write_text(daily_case('reopen'))
            subprocess.run(['nsh','-v','test','--target','macos',tmp.name],cwd=root.parent,env=child_env,check=True)
            assert saved_images()==[], "unlinked draft bytes survived removal"
            assert picture.is_file(), "the original file must survive"
            print('Versions, context, keyboard, clipboard, file drop, reopen and last image removal OK')
            return
        if intent:
            assert run.returncode==0
            rule=cli('auto',encode(dict(action='list')))['rules'][0]
            spec=rule['spec']
            assert not rule['enabled'] and spec['team']==['claude','codex'] and spec['time']=='15:00' and spec['day']==5
            assert spec['access']=='read' and '决定' in spec['prompt'] and len(cli('list'))==1
            notes=cli('memory',encode(dict(action='list',session=1)))
            assert {(m['scope'],m['body']) for m in notes['entries']}=={('instruction','使用 pnpm 10\n使用 pnpm'),('session','保留旧版客户端')},notes
            import sqlite3
            with sqlite3.connect(home/'runtime/legato.sqlite3') as conn:
                jobs=conn.execute("SELECT harness FROM turns JOIN auto_drafts d ON d.turn=turns.id ORDER BY turns.id").fetchall()
                assert jobs==[('codex',)]*4+[('claude',)],jobs
                assert not conn.execute("SELECT 1 FROM auto_runs").fetchone()
            print("Scoped instructions, session memory, review preview and Friday dual review saved disabled OK")
            return
        if auto:
            assert run.returncode==0
            rules=cli('auto',encode(dict(action='list')))
            h=cli('auto',encode(dict(action='history',id=3)))
            assert len(h)==1 and h[0]['state']=='done' and h[0]['visible']==0,h
            assert len(cli('list'))==1 and rules['notes'][0]['seen']==1,rules
            assert rules['rules'][0]['spec']['access']=='scope'
            print('desktop automation planner, permission, run history and notification OK',flush=True)
            return
        if memory:
            assert run.returncode==0
            notes=cli('memory',encode(dict(action='list',session=1)))
            receipt=cli('receipt',3)
            assert len(cli('list'))==1 and len(notes['entries'])==4
            by_id={n['id']:n for n in notes['entries']}
            assert by_id[3]['body']=='项目长期支持旧版客户端。' and by_id[3]['rev']==3
            assert by_id[4]['scope']=='session' and '只核对接口' in by_id[4]['body']
            assert notes['native'][0]['body']=='保留公开接口。'
            assert receipt['excluded']==['m:3'] and not receipt['resumed']
            for actual in [encode(receipt['sent']),encode(srv.requests[-1])]:
                assert '新接口需要兼容 v1 客户端' in actual and '审查时用中文回复' in actual and '项目长期支持旧版' not in actual,actual
            print('desktop memory extraction, confirmation, exclusion and receipt OK',flush=True)
            return
        if flow:
            work=cli('flows',1)
            print('workflow states',[(f['title'],f.get('error'),[(r['version'],r['state'],[(k,st.get('phase'),st.get('state')) for k,st in r['steps'].items()]) for r in f['runs']]) for f in work['items']],flush=True)
            assert run.returncode==0 and len(work['items'])==1
            f=work['items'][0]
            assert len(f['versions'])==2 and f['runs'][0]['version']==2 and f['runs'][0]['state']=='done'
            assert 'if (!items.length)' in file.read_text()
            assert '检查了真实补丁' in f['runs'][0]['steps']['review']['output']
            assert 'compat.ts' not in encode(work['templates']) and len(work['templates'])==1
            assert len(cli('list'))==1 and not work['inbox']
            print('desktop workflow proposal, apply, approval, review and template OK',flush=True)
            return
        if team:
            doc=cli('show',1)
            print('rounds',[(t['round']['state'],[(m['state'],m['error']) for m in t['round']['members']]) for t in doc['turns']],flush=True)
            assert run.returncode==0
            first=doc['turns'][0]['round']
            assert first['picked']==first['members'][2]['session'] and 'items.length > 0' in file.read_text()
            assert len(cli('list'))==2
            second=cli('show',cli('list')[0]['session'])['turns']
            pair=second[0]['round']['members']
            assert len(pair)==3 and pair[0]['session']!=pair[1]['session'] and pair[2]['kind']=='guest'
            assert second[1]['harness']=='claude' and second[1]['state']=='done' and second[0]['round']['picked']==pair[0]['session']
            native=[cli('show',m['session'])['turns'][0]['native'] for m in pair]
            assert native[0] and native[0]!=native[1]
            assert len(second[2]['round']['lines'])==3 and second[2]['round']['state']=='done',second[2]['round']['state']
            print('desktop parallel, fusion, merge, duplicate instances and discussion OK',flush=True)
            return
        if command:
            assert run.returncode==0
            turn,=cli('show',1)['turns']
            assert turn['state']=='done' and turn['checks']==turn['passed']==1
            assert not cli('grants',encode(dict(session=1)))
            print('desktop command receipt, project grant and revoke OK',flush=True)
            return
        if project:
            doc=cli('show',1)
            print('project states',[(t['harness'],t['state'],t.get('error')) for t in doc['turns']],flush=True)
            assert run.returncode==0 and cli('status')['worker']
            a,b,c=doc['turns']
            assert a['native']==c['native'] and a['options']['access']=='ask' and c['options']['access']=='ask'
            if retry:
                assert b['options']['access']=='read' and 'items.length' not in file.read_text()
                assert not file.with_name('compat.test.ts').exists()
                assert len(cli('list'))==2
                version,=cli('show',2)['turns']
                assert version['harness']=='codex' and version['state']=='done'
                assert version['prompt']==a['prompt'] and version['options']['access']!='full'
                assert len([e for e in doc['activity'] if e['kind']=='diff'])==2
                print('desktop undo + edit draft, restore + retry cross agent, switch both versions OK',flush=True)
                return
            assert b['options']['access']=='read' and 'items.length' in file.read_text()
            assert 'items.length' in encode([x for x in srv.requests if x[0]=='codex'])
            assert '空数组测试' in encode(srv.requests[-1])
            assert 'first([])' in file.with_name('compat.test.ts').read_text()
            assert len([e for e in doc['activity'] if e['kind']=='diff'])==2
            print('desktop project approval + diff + review + return OK',flush=True)
            return
        doc=cli('show',2) if len(cli('list'))>1 else {'turns':[]}
        print('turn states',[(t['harness'],t['state'],t.get('error')) for t in doc['turns']],flush=True)
        assert run.returncode==0 and cli('status')['worker']
        a,b,c=doc['turns']
        assert a['native']==c['native'] and b['native']!=a['native']
        assert b['handoff']['transferred']==[1,2] and c['handoff']['transferred']==[3,4]
        assert '第一轮' in encode(srv.requests[1]) and '第二轮' in encode(srv.requests[2])
        assert 'v1' in encode(srv.tool_result) and not cli('inbox')
        assert [m['role'] for m in cli('show',3)['messages']]==['user','question','answer','assistant']
        print('desktop relay and answer verified',flush=True)
    finally:
        tmp.unlink(missing_ok=True)
        if cli('status')['worker']:
            cli('stop')
            for q in cli('inbox'):
                cli('cancel',q['turn'])
            for s in cli('list'):
                for t in cli('show',s['session'])['turns']:
                    if t['state'] in ('waiting','running'):
                        cli('cancel',t['turn'])
            wait_for(lambda:not cli('status')['worker'])

def relay():
    session=cli('new','测试会话')['session']
    assert session==1
    ids={}
    for i,(h,indices) in enumerate([('claude',[0]),('codex',[0,1,2]),('claude',[0,1,2,3,4])]):
        key=f'test-{i}'
        t=cli('send',session,h,marks[i*2],'--key',key)['turn']
        assert cli('send',session,h,marks[i*2],'--key',key)['deduplicated']
        doc=cli('once')
        turn=doc['turns'][-1]
        assert turn['state']=='done',turn
        assert len(doc['messages'])==2*i+2
        assert turn['handoff']['transferred']==[[],[1,2],[3,4]][i]
        assert ids.setdefault(h,turn['native'])==turn['native']
        assert srv.requests[-1][0]==h
        check(srv.requests[-1][1],indices)
        assert cli('events',t)
        print('turn',t,h,turn['handoff'],flush=True)
    assert [m['body'] for m in cli('show',session)['messages'][:5]]==marks
    assert len(ids)==2 and len(srv.requests)==3
    assert cli('once')=={'idle':True}

def errors():
    for status,detail,expect in [(403,'用户额度不足','额度受限'),(403,'Not logged in','登录不可用')]:
        srv.failure=(status,detail+' fixture-private-detail')
        sid=cli('new','失败不进入原文')['session']
        tid=cli('send',sid,'claude','合成测试')['turn']
        doc=cli('once')
        failed=doc['turns'][-1]
        assert failed['state']=='failed' and expect in failed['error'],failed
        assert not doc['messages'] and not doc['bindings']
        assert 'fixture-private-detail' not in encode([doc,cli('events',tid)])
        print('error classification',status,expect,'OK',flush=True)
    srv.failure=None

def questions():
    worker=subprocess.Popen(base+['serve'],start_new_session=True,**options)
    try:
        wait_for(lambda:cli('status')['worker'])
        cli('once',fail=True)
        # Switch twice through the terminal client. The new Codex turn reuses its native thread.
        typed='\n'.join(['/codex','再看一遍','/claude','结束检查','/exit',''])
        chat=subprocess.run(base+['chat','1','claude'],input=typed,timeout=40,**options)
        assert chat.returncode==0,(chat.stderr[:210],chat.stdout[-240:])
        view=cli('show',1)
        turns=view['turns']
        assert len(turns)==5 and all(t['state']=='done' for t in turns),turns[-2:]
        assert turns[3]['native']==turns[1]['native'] and turns[4]['native']==turns[0]['native']
        assert turns[3]['handoff']['transferred']==[5,6] and turns[4]['handoff']['transferred']==[7,8]
        assert marks[4] in encode(srv.requests[-2][1]) and '再看一遍' in encode(srv.requests[-1][1])
        print('chat switching + native reuse OK',flush=True)
        for h in ['claude','codex']:
            q='保留哪个版本？'
            opts=[{'label':'v1','description':'保留旧版'},{'label':'v2','description':'升级'}]
            if h=='claude':
                srv.tool=('AskUserQuestion',{'questions':[{'question':q,'header':'兼容性','multiSelect':False,'options':opts}]})
            else:
                srv.tool=('request_user_input',{'questions':[{'id':'choice','header':'兼容性','question':q,'options':opts}]})
            srv.tool_result=None
            sid=cli('new','独立问答')['session']
            t=cli('send',sid,h,'确认版本',*(['--plan'] if h=='codex' else []))['turn']
            source=wait_for(lambda:cli('inbox') or (cli('show',sid)['turns'][-1]['state'] not in ('running','waiting','queued') and ['finished']))
            assert source[0]!='finished',(h,cli('show',sid)['turns'][-1])
            req=source[0]
            assert req['turn']==t and req['fields'][0]['question']==q
            assert cli('inbox')==source
            cli('answer',req['id'],'v1')
            cli('answer',req['id'],'v2',fail=True)
            wait_for(lambda:cli('show',sid)['turns'][-1]['state'] not in ['queued','waiting','running'])
            doc=cli('show',sid)
            assert doc['turns'][-1]['state']=='done',doc['turns']
            assert 'v1' in encode(srv.tool_result)
            assert [x['role'] for x in doc['messages']]==['user','question','answer','assistant']
            assert not cli('inbox')
            print('question',h,'OK',flush=True)
        srv.tool=None
        srv.delay=True
        sid=cli('new','停止执行')['session']
        t=cli('send',sid,'codex','等待中断')['turn']
        assert srv.started.wait(10)
        cli('cancel',t)
        wait_for(lambda:cli('show',sid)['turns'][-1]['state']!='running')
        assert cli('show',sid)['turns'][-1]['state']=='cancelled',cli('show',sid)['turns']
        assert cli('events',t)[-1]['kind']=='interrupted'
        print('active cancellation OK',flush=True)
        srv.release.set()
        cli('stop')
        assert worker.wait(timeout=8)==0
    finally:
        if worker.poll() is None:
            os.killpg(worker.pid,signal.SIGTERM)
            worker.wait(timeout=4)

def delivery():
    """Real app-server and SDK, isolated in the loopback-only sandbox above."""
    repo=home/'workspace'
    def git(*args):
        return subprocess.check_output(['/usr/bin/git',*args],cwd=repo,env=env,text=True)
    git('init','-q','-b','main')
    git('config','user.name','QA')
    git('config','user.email','qa@example.invalid')
    git('init','--bare','-q',str(home/'remote.git'))
    git('remote','add','origin',str(home/'remote.git'))
    path=repo/'demo.md'
    path.write_text('first')
    git('add',path.name)
    git('commit','-qm','base')
    path.write_text('second')
    for h,op,access,answer in [('codex','status','read',None),('claude','stage','ask','批准'),
                               ('codex','commit','ask','批准'),('claude','push','full','拒绝'),
                               ('codex','push','ask','批准'),('codex','force','full','拒绝'),
                               ('claude','amend','auto','拒绝'),('codex','delete','full','拒绝')]:
        sid=cli('new',op,repo)['session']
        args=dict(action=op,paths=path.name if op in ('stage','commit') else '',message='demo',branch='main')
        srv.tool=(('mcp__legato__' if h=='claude' else '')+'legato_git',args)
        srv.tool_result=None
        turn=cli('send',sid,h,'Git test','--access',access)['turn']
        process=subprocess.Popen(base+['once'],**options)
        try:
            if answer:
                req=wait_for(lambda:cli('inbox') or process.poll()!=None)
                assert isinstance(req,list),(op,cli('events',turn))
                assert req[0]['fields'][0]['kind']=='git'
                cli('answer',req[0]['id'],encode({'decision':answer}))
            out,err=process.communicate(timeout=32)
            assert not process.returncode,err
            doc=json.loads(out)
            log=doc['activity'][-1]['data']
            assert doc['turns'][-1]['state']=='done',doc['turns']
            assert log['ok']==(answer!='拒绝'),(op,log)
            if op=='stage': assert git('show',':demo.md')=='second'
            if op=='commit': assert git('show','HEAD:demo.md')=='second'
            if op=='push': assert bool(git('ls-remote','origin','refs/heads/main'))==(answer=='批准')
            print(op,h,answer,'OK',flush=True)
        finally:
            if process.poll() is None:process.kill();process.wait()

def lost_exit():
    """Stop only this test's sandboxed worker, leaving a short-lived child running."""
    if Path(binary).parent.name == 'MacOS':
        env.pop('LEGATO_BRIDGE', None)
    project = home/'workspace'
    script = project/'check_compat.py'
    counter, release = project/'counter.txt', home/'finish'
    script.write_text("""from pathlib import Path
import time
with Path('counter.txt').open('a') as f:
    f.write('X')
print('CHECK_BEGAN', flush=True)
for _ in range(150):
    if Path('../finish').exists(): break
    time.sleep(0.1)
""")
    sid = cli('new', 'Lost command exit', project)['session']
    srv.tool = ('legato_run', dict(command='python3 check_compat.py'))
    turn = cli('send', sid, 'codex', 'Run compatibility check', '--access', 'ask')['turn']
    follow = cli('send', sid, 'claude', 'Fix after review', '--queue')['turn']
    worker = subprocess.Popen(base+['once'], start_new_session=True, **options)
    def control(action, fail=False, **args):
        return cli('continuity', encode(dict(session=sid, turn=turn, action=action, **args)), fail=fail)
    try:
        q = wait_for(lambda:cli('inbox'))
        cli('answer', q[0]['id'], '仅允许本次')
        wait_for(lambda:any('CHECK_BEGAN' in e['data'].get('tail', '') for e in cli('show', sid)['activity'] if e['kind']=='action'))
        assert counter.read_text() == 'X'
        worker.kill()
        worker.wait(timeout=5)
        assert cli('once')['idle']
        assert [t['state'] for t in cli('show',sid)['turns']] == ['unknown','blocked']
        live = control('inspect')
        assert live['active'] and not live['checks'] and 'CHECK_BEGAN' in live['last']['tail'], live
        assert live['observed']['paths'] == ['workspace/counter.txt'],live
        assert not live['files']
        control('resume', fail=True, target='claude', evidence=live['token'], confirmed=True)
        release.touch()
        wait_for(lambda:not control('inspect')['active'])
        ev = control('inspect')
        assert not ev['checks'] and ev['commands'][0]['ended'] is False
        counter.write_text('X+human')
        control('resume', fail=True, target='claude', evidence=ev['token'], confirmed=True)
        current = control('inspect')
        args = dict(target='claude', evidence=current['token'], confirmed=True, readOnly=True)
        srv.tool = None
        next_turn = control('resume', **args)['turn']
        control('resume', fail=True, **args)
        turns = {t['turn']:t for t in cli('once')['turns']}
        assert turns[next_turn]['state']=='done' and turns[follow]['state']=='blocked',turns
        for token in ['CHECK_BEGAN', 'workspace/counter.txt', 'python3 check_compat.py']:
            assert token in encode(srv.requests[-1])
        assert cli('once')['idle'] and counter.read_text() == 'X+human'
        print('Worker crash, single command, live child gate, lost exit, stale preview, one handoff, no replay OK')
    finally:
        release.touch(exist_ok=True)
        if worker.poll() is None:
            worker.kill()
            worker.wait(timeout=5)

def long_handoff():
    """Actual CLI and loopback model, 500 / 1000 turns and an early pinned reply."""
    import sqlite3
    if Path(binary).parent.name == 'MacOS':
        env.pop('LEGATO_BRIDGE', None)
    cases = [(1000, 'claude'), (10000, 'codex')] if '--decision-handoff' in sys.argv else [(500, 'codex'), (1000, 'claude')]
    for size, target in cases:
        sid = cli('new', 'Long session', home/'workspace')['session']
        source = 'codex' if target == 'claude' else 'claude'
        database = home/'runtime/legato.sqlite3'
        with sqlite3.connect(database) as db:
            for i in range(1, size + 1):
                prompt = f'Probe data {i}'
                reply = f'RESULT-{i}-END ' + 'synthetic data ' * 30
                t = db.execute("INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(?,?,?,?,'done')",
                               (sid, f'seed-{sid}-{i}', source, prompt)).lastrowid
                db.executemany("INSERT INTO messages(turn,role,body) VALUES(?,?,?)",
                               [(t,'user',prompt), (t,'assistant',reply)])
                if i == 2:
                    db.execute('INSERT INTO kept VALUES(?)', (t,))
        cli('continuity', encode(dict(session=sid, action='add', title='preserve V1', revision=0)))
        def decision(action, **kwargs):
            return cli('mission',encode(dict(action=action,session=sid,**kwargs)))
        if '--decision-handoff' in sys.argv:
            previous = decision('record', topic='login', body='SUPERSEDED-TOKEN')
            decision('edit', id=previous['id'], body='ACTIVE-ONLY-728')
        turn = cli('send', sid, target, 'Read the handoff')['turn']
        started = time.monotonic()
        doc = cli('once')
        elapsed = round(time.monotonic() - started, 3)
        assert doc['turns'][-1]['state'] == 'done', str(doc['turns'][-1])[:250]
        receipt = cli('receipt', turn)
        assert receipt['compressed']
        recent = [r for r in receipt['sent'] if r['role'] == 'assistant']
        wire = encode(srv.requests[-1])
        if '--decision-handoff' in sys.argv:
            assert 'ACTIVE-ONLY-728' in wire and 'SUPERSEDED-TOKEN' not in wire
            assert any(m.get("role")=="decision" and "ACTIVE-ONLY-728" in m["body"] for m in receipt["sent"])
        assert 'RESULT-2-END' in wire and f'RESULT-{size}-END' in wire and 'preserve V1' in wire
        assert 'RESULT-10-END' not in wire and 'Probe data 10' in wire
        with sqlite3.connect(database) as db:
            original = db.execute("SELECT count(*) FROM messages JOIN turns ON turns.id=messages.turn WHERE session=? AND turn<?", (sid,turn)).fetchone()
            assert original == (2*size,)
        print(f'{source} -> {target}: {size} turns, {elapsed}s including local model and CLI, '
              f'pinned #2 and #{size-len(recent)+2}..{size} verbatim, earlier excerpt, {2*size} source messages retained', flush=True)

def handoff():
    # Real CLI and SDK on a loopback-only sandbox. The simulated model
    # requests a native plan tool or the cross-harness status tool.
    if Path(binary).parent.name=='MacOS':env.pop('LEGATO_BRIDGE',None)
    for h,name in [('codex','legato_tasks'),('claude','mcp__legato__legato_tasks'),('claude','TodoWrite')]:
        sid=cli('new',name,home/'workspace')['session']
        args=({'todos':[dict(content="compatibility",status="in_progress",activeForm="checking")]} if name=='TodoWrite'
              else {'steps':encode([dict(step='compatibility',status='inProgress')])})
        srv.tool=(name,args)
        srv.tool_result=None
        t=cli('send',sid,h,'organize','--stage')['turn']
        assert cli('once')['idle']
        token=cli('show',sid)['queue']['token']
        req=encode(dict(session=sid,action='one',turn=t,token=token))
        cli('continuity',req)
        cli('continuity',req,fail=True)
        doc=cli('once')
        assert doc['turns'][-1]['state']=='done',doc['turns'][-1]
        assert doc['tasks']['items'] and doc['tasks']['items'][0]['status']=='inProgress',(h,name,doc['tasks'],str(srv.tool_result)[:190])
        item=doc['tasks']['items'][0]
        cli('continuity',encode(dict(session=sid,action='rename',revision=doc['tasks']['rev'],id=item['id'],title='keep V1')))
        srv.tool=None
        nxt='codex' if h=='claude' else 'claude'
        t=cli('send',sid,nxt,'review')['turn']
        assert cli('once')['turns'][-1]['state']=='done'
        assert any('keep V1' in r['body'] for r in cli('receipt',t)['sent'])
        print(h,name,'->',nxt,'staging, release, plan and updated checklist receipt OK',flush=True)

    # A thread opened before the user enabled a checklist has no dynamic
    # task tool. Recreate it with verbatim history when that boundary changes.
    sid=cli('new','scratch checklist')['session']
    cli('send',sid,'codex','remember-first-message')
    original=cli('once')['turns'][-1]
    assert original['state']=='done' and 'legato_tasks' not in srv.offered
    cli('continuity',encode(dict(session=sid,action='add',revision=0,title='scratch-check')))
    srv.tool=('legato_tasks',{'steps':encode([dict(step='scratch-check',status='completed')])})
    cli('send',sid,'codex','check progress')
    view=cli('once')
    update=view['turns'][-1]
    assert update['state']=='done' and update['handoff']['rebuilt'],update
    assert update['native']!=original['native']
    assert 'legato_tasks' in srv.offered and 'remember-first-message' in encode(srv.requests[-1])
    assert view['tasks']['items'][0]['suggestion']['status']=='completed',view['tasks']
    srv.tool=None
    print('Existing scratch thread reopened with the task tool, original text and protected user status OK',flush=True)
    # Explicit per-session policy. A definite quota refusal can be switched,
    # but a write-capable job or a recommendation must not auto-run.
    srv.failure=(403,'用户额度不足')
    for mode,access in [('auto','read'),('suggest','read'),('auto','ask'),('manual','read')]:
        sid=cli('new','replacement',home/'workspace')['session']
        if mode!='manual': cli('continuity',encode(dict(session=sid,action='policy',revision=0,mode=mode,target='codex',allow=True)))
        calls=len(srv.requests)
        t=cli('send',sid,'claude','synthetic','--access',access)['turn']
        doc=cli('once')
        x=doc['turns'][-1]
        if mode=='auto' and access=='read':
            assert x['state']=='done' and x['harness']=='codex' and x['options']['route']['from']=='claude',x
            assert len(srv.requests)==calls+1
        else:
            assert x['state']=='failed' and len(srv.requests)==calls,x
            assert x['recovery']['target']==('' if mode=='manual' else 'codex')
        print(mode,access,'quota replacement policy OK',flush=True)

def permissions():
    for h in ['claude','codex']:
        models=cli('models',h)
        assert models and all(m['id'] and m['title'] and isinstance(m['levels'],list) for m in models),models
        print(h,len(models),'models, native listing OK',flush=True)
    assert not srv.requests
    # Newer unittest runners exit with status 5 on empty discovery.
    (home/'workspace/test_check.py').write_text(
        'import unittest\nfrom pathlib import Path\nclass Check(unittest.TestCase):\n'
        '    def test_workspace(self):\n        self.assertEqual(Path("notes.md").read_text(), "before")\n')
    path=home/'workspace/notes.md'
    for case,h in [('deny','claude'),('stale','codex'),('read','claude'),('reject-command','codex'),('approve-command','claude'),('auto','codex')]:
        path.write_text('before')
        sid=cli('new',case,path.parent)['session']
        command=case.endswith('command')
        name='legato_run' if command else 'legato_edit'
        args={'command':'python3 -m unittest'} if command else {'path':path.name,'old':'before','new':'after'}
        srv.tool=(('mcp__legato__' if h=='claude' else '')+name,args)
        srv.tool_result=None
        mode=case if case in ('read','auto') else 'ask'
        t=cli('send',sid,h,'项目验证','--access',mode)['turn']
        process=subprocess.Popen(base+['once'],**options)
        try:
            if mode=='ask':
                req=wait_for(lambda:cli('inbox') or process.poll()!=None)
                assert isinstance(req,list),(case,cli('events',t))
                assert req[0]['fields'][0]['kind']==('command' if command else 'write')
                q=req[0]['id']
                if case=='stale':path.write_text('manual change')
                cli('answer',q,'ok',fail=True)
                decision='批准' if case in ('stale','approve-command') else '拒绝'
                cli('answer',q,encode({'decision':decision,'feedback':'keep original'}))
                cli('answer',q,'批准',fail=True)
            out,err=process.communicate(timeout=25)
            assert not process.returncode,err
            doc=json.loads(out)
            log=doc['activity'][-1]['data']
            assert doc['turns'][-1]['state']=='done',doc['turns']
            assert log['ok']==(case in ('auto','approve-command')),(case,log)
            assert path.read_text()=={'auto':'after','stale':'manual change'}.get(case,'before')
            if case in ('deny','reject-command'):assert 'keep original' in encode(srv.tool_result)
            if case=='stale':assert '文件已改变' in log['body']
            print(case,h,'OK',flush=True)
        finally:
            if process.poll() is None:process.kill();process.wait()

def engineering():
    """Real SDK / CLI, loopback model only. Verify actual command receipts."""
    project=home/'workspace'
    (project/'demo.txt').write_text('before\n')
    command_fixture(project)
    sid=cli('new','Engineering',project)['session']
    def dispatch(h,task,tool,args,access,approval=None,before_reply=None):
        srv.tool=(tool,args)
        srv.tool_result=None
        turn=cli('send',sid,h,task,'--access',access)['turn']
        process=subprocess.Popen(base+['once'],**options)
        try:
            if approval:
                q=wait_for(lambda:cli('inbox') or process.poll() is not None)
                assert isinstance(q,list),cli('events',turn)
                assert len(q[0]['fields'][0]['options'])==4
                field=q[0]['fields'][0]
                assert field['argv']==args['command'].split()
                assert field['cwd']==str(Path(field['project'])/args.get('path','.'))
                assert field['cwd'] not in field['patch']
                if before_reply:before_reply()
                cli('answer',q[0]['id'],approval)
            out,err=process.communicate(timeout=32)
            assert process.returncode==0,err[:240]
            doc=json.loads(out)
            assert doc['turns'][-1]['state']=='done',doc['turns'][-1]
            return doc['turns'][-1],[e['data'] for e in doc['activity'] if e['turn']==turn]
        finally:
            if process.poll() is None:process.kill();process.wait()
    a,log=dispatch('claude','Read demo','Read',dict(file_path=str(project/'demo.txt')),'read')
    assert log[-1]['ok'] and 'before' in log[-1]['body'],log
    line=dict(command='python3 -m unittest test_task')
    b,log=dispatch('codex','Check now','legato_run',line,'ask','本次会话允许')
    assert b['passed']==1 and (project/'runs.txt').read_text()=='X',log
    c,log=dispatch('claude','Check again','mcp__legato__legato_run',line,'ask')
    assert c['native']!=a['native'] and c['handoff']['rebuilt']
    assert c['passed']==1 and (project/'runs.txt').read_text()=='XX',log
    assert len(cli('grants',encode(dict(session=sid))))==1
    d,log=dispatch('claude','Now full','Write',dict(file_path=str(project/'new.txt'),content='native write\n'),'full')
    assert d['written']==1 and (project/'new.txt').read_text()=='native write\n',log
    preview=cli('changes',encode(dict(session=sid,turn=d['turn'])))
    assert preview['files'][0]['path']=='new.txt'
    cli('changes',encode(dict(session=sid,turn=d['turn'],action='restore',token=preview['token'],keys=['new.txt:0'])))
    assert not (project/'new.txt').exists()
    e,log=dispatch('claude','Downgrade','mcp__legato__legato_run',line,'read')
    assert not log[-1]['ok'] and e['native']!=d['native'] and (project/'runs.txt').read_text()=='XX'
    sid=cli('new','Native Codex',project)['session']
    f,log=dispatch('codex','Native read','exec_command',dict(cmd='cat demo.txt',workdir=str(project)),'full')
    assert log[-1]['ok'] and 'before' in log[-1]['body'],log
    print('Native read, approval, permission-transition rebuild, session grant, native write, undo, downgrade OK')
    # Every request starts a new CLI and a new session. A successful process
    # must append exactly one character. A rejected one must not start.
    other=home/'second'/project.name
    sub=project/'sub'
    script=project/'test_task.py'
    for target in (other,sub):
        target.mkdir(parents=True)
        (target/script.name).write_bytes(script.read_bytes())
    def run(label,approval,expected,root=project,args=line,change=None):
        nonlocal sid
        sid=cli('new',label,root)['session']
        tool='legato_exec' if 'path' in args else 'legato_run'
        _,log=dispatch('codex',label,tool,args,'ask',approval,change)
        assert log[-1]['ok']==expected,(label,log)
        return cli('grants',encode(dict(session=sid)))
    run('Session grant does not follow','拒绝',False)
    run('Once','仅允许本次',True)
    grants=run('Save','此项目始终允许',True)
    assert len(grants)==1 and grants[0]['session']==0,grants
    run('Reuse',None,True)
    run('Other project','拒绝',False,root=other)
    run('Subdirectory','拒绝',False,args=dict(line,path='sub'))
    run('Arguments','拒绝',False,args=dict(command=line['command']+' -v'))
    assert (project/'runs.txt').read_text()=='XXXXX'
    assert not (sub/'runs.txt').exists() and not (other/'runs.txt').exists()
    assert cli('grants',encode(dict(session=sid,revoke=grants[0]['id'])))==[]
    run('Revoked','拒绝',False)
    def change():
        script.write_text(script.read_text()+'# new script version\n')
    assert not run('Pending approval changed','此项目始终允许',False,change=change)
    assert (project/'runs.txt').read_text()=='XXXXX'
    run('Reauthorize','此项目始终允许',True)
    change()
    assert not run('Script changed','拒绝',False)
    assert (project/'runs.txt').read_text()=='XXXXXX'
    plain=project/'check'
    plain.write_text('from pathlib import Path\nPath("counter").write_text("original")\n')
    command=dict(command='python3 check')
    run('Remember extensionless script','此项目始终允许',True,args=command)
    assert (project/'counter').read_text()=='original'
    plain.write_text(plain.read_text().replace('original','changed'))
    assert not run('Recheck extensionless script','拒绝',False,args=command)
    assert (project/'counter').read_text()=='original'
    print('Single, session, project, process restart, scope, script and extensionless script checks, revoke and exact counts OK')

    # An actual subprocess group, including its child, must stop on cancel.
    (project/'long_run.py').write_text('''import os,subprocess,sys
from pathlib import Path
child=subprocess.Popen([sys.executable, "-c", "import time; time.sleep(40)"])
Path("command-pids").write_text(f"{os.getpid()} {child.pid}")
print("READY_TO_CANCEL",flush=True)
child.wait()
''')
    sid=cli('new','Cancel command',project)['session']
    srv.tool=('legato_run',dict(command='python3 long_run.py'))
    turn=cli('send',sid,'codex','Interrupt command','--access','ask')['turn']
    process=subprocess.Popen(base+['once'],**options)
    try:
        q=wait_for(lambda:cli('inbox'))
        cli('answer',q[0]['id'],'仅允许本次')
        wait_for(lambda:any('READY_TO_CANCEL' in e.get('data',{}).get('tail','') for e in cli('show',sid)['activity'] if e['kind']=='action'))
        pids=list(map(int,(project/'command-pids').read_text().split()))
        assert len(pids)==2
        def stopped(pid):
            try:os.kill(pid,0)
            except ProcessLookupError:return True
            return False
        assert not any(map(stopped,pids))
        cli('cancel',turn)
        process.communicate(timeout=12)
        wait_for(lambda:all(map(stopped,pids)))
        assert cli('show',sid)['turns'][-1]['state']=='cancelled',cli('show',sid)['turns'][-1]
        assert cli('events',turn)[-1]['kind']=='interrupted'
        assert not cli('inbox')
        (project/'command-pids').unlink()
        cli('once')
        assert not (project/'command-pids').exists()
        print('Live output before completion, parent and child stopped, no duplicate run OK')
    finally:
        if process.poll() is None:
            cli('cancel',turn)
            process.communicate(timeout=12)

def transport():
    """A/B using a real Codex App Server and local HTTP only. No account needed."""
    wrapper=home/'codex-probe'
    pidfile=home/'starts'
    import shlex
    wrapper.write_text('#!/bin/sh\necho $$ >> '+shlex.quote(str(pidfile))+'\nexec '+shlex.quote(env['LEGATO_CODEX'])+' "$@"\n')
    wrapper.chmod(0o700)
    env['LEGATO_CODEX']=str(wrapper)
    config=home/'.codex/config.toml'
    (home/'.codex/auth.json').write_text(encode({'OPENAI_API_KEY':'sk-local-test-only'}))
    config.write_text(f'model="gpt-5.4"\nopenai_base_url="http://127.0.0.1:{port}/v1"\n')
    before=config.read_bytes()
    project=home/'workspace'
    sid=cli('new','旧版原生线程',project)['session']
    env['LEGATO_CODEX_TRANSPORT']='native'
    tid=cli('send',sid,'codex','original-marker')['turn']
    old=cli('once')
    old_turn=old['turns'][0]
    print('control',srv.upgrades,old_turn['codex'],flush=True)
    assert old_turn['state']=='done' and srv.upgrades>0 and len(srv.requests)==1,old_turn
    env.pop('LEGATO_CODEX_TRANSPORT')
    srv.upgrades=0
    def launch():
        proc=subprocess.Popen(base+['serve'],start_new_session=True,**options)
        wait_for(lambda:cli('status')['worker'])
        return proc
    def turn(sid,marker,h='codex',flags=()):
        previous=len(srv.requests)
        start=time.monotonic()
        tid=cli('send',sid,h,marker,*flags)['turn']
        def finished():
            t=cli('show',sid)['turns'][-1]
            return t if t['turn']==tid and t['state'] not in ('running','queued','waiting') else None
        t=wait_for(finished)
        print(marker,round(time.monotonic()-start,3),t['codex'],flush=True)
        assert t['state']=='done' and len(srv.requests)==previous+1 and srv.upgrades==0,(t,srv.upgrades)
        if h=='codex':
            meta=t['codex']
            assert meta['transport']=='http' and meta['retries']==0
            assert 0<=meta['readyMs']<=meta['firstMs']<=meta['elapsedMs']
        return t
    worker=launch()
    try:
        migrated=turn(sid,'migrate-1')
        assert migrated['codex']['forked'] and migrated['native']!=old_turn['native']
        assert 'original-marker' in encode(srv.requests[-1]) and 'legato_edit' in srv.offered
        before_count=len(pidfile.read_text().splitlines())
        turn(sid,'claude-bridge',h='claude')
        again=turn(sid,'reuse-2')
        assert again['codex']['reused'] and again['native']==migrated['native']
        assert before_count==len(pidfile.read_text().splitlines())
        assert 'claude-bridge' in encode(srv.requests[-1])
        other=cli('new','isolated',project)['session']
        cold=turn(other,'new-session-3')
        assert not cold['codex']['reused'] and 'original-marker' not in encode(srv.requests[-1])
        pid=int(pidfile.read_text().splitlines()[-1])
        os.kill(pid,signal.SIGKILL) # Only the isolated test child, after its turn has completed.
        time.sleep(.3)
        restored=turn(other,'restored-4')
        assert not restored['codex']['reused'] and cold['native']==restored['native']
        assert 'new-session-3' in encode(srv.requests[-1])
        assert turn(sid,'reuse-5')['codex']['reused']
        changed=turn(sid,'change-permission-6',flags=('--access','ask'))
        assert not changed['codex']['reused'] and changed['native']==again['native']
        assert config.read_bytes()==before
        config.write_bytes(before+b'# edited in fixture\n')
        refreshed=turn(sid,'config-7',flags=('--access','ask'))
        assert not refreshed['codex']['reused'] and refreshed['native']==changed['native']
        cli('stop')
        assert worker.wait(timeout=10)==0
        env['LEGATO_CODEX_TRANSPORT']='native'
        count=len(srv.requests)
        cli('send',sid,'codex','native-8')
        restored_native=cli('once')['turns'][-1]
        assert restored_native['state']=='done' and restored_native['codex']['forked']
        assert restored_native['native']!=changed['native'] and srv.upgrades>0
        assert len(srv.requests)==count+1 and 'config-7' in encode(srv.requests[-1])
        assert config.read_bytes()==before+b'# edited in fixture\n'
        print('HTTP transport, history, warm reuse, isolation, recovery, options and native rollback OK',flush=True)
    finally:
        if worker.poll() is None:
            os.killpg(worker.pid,signal.SIGTERM)
            worker.wait(timeout=5)

def projects():
    for h in ['claude','codex']:
        sid=cli('new','项目写入',home/'workspace')['session']
        path=home/'workspace'/(h+'.txt')
        path.write_text('original\n')
        srv.tool=(('mcp__legato__' if h=='claude' else '')+'legato_edit',{'path':path.name,'old':'original','new':'verified-'+h})
        srv.tool_result=None
        t=cli('send',sid,h,'调整文件','--access','ask')['turn']
        process=subprocess.Popen(base+['once'],**options)
        try:
            req=wait_for(lambda:cli('inbox') or process.poll()!=None)
            print(h,'tools',srv.offered,'events',encode(cli('events',t))[:750],str(srv.tool_result)[:300],flush=True)
            assert isinstance(req,list),cli('show',sid)['turns']
            assert path.read_text()=='original\n' and '+verified-'+h in req[0]['fields'][0]['patch']
            cli('answer',req[0]['id'],'批准')
            out,err=process.communicate(timeout=25)
            assert not process.returncode,err
            assert path.read_text()=='verified-'+h+'\n',out[:400]
            assert json.loads(out)['turns'][-1]['state']=='done',out[:600]
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        srv.tool=None
        next_h='codex' if h=='claude' else 'claude'
        cli('send',sid,next_h,'Review 刚才的实现')
        view=cli('once')
        assert view['turns'][-1]['state']=='done',view['turns']
        assert '+verified-'+h in encode(srv.requests[-1]),srv.requests[-1]
        if h=='codex':
            cli('send',sid,h,'检查一下文件位置')
            continued=cli('once')
            assert continued['turns'][-1]['state']=='done' and 'legato_edit' in srv.offered,srv.offered
        print(h,'approved, on-disk diff and review transfer OK',flush=True)
def automation():
    """Real isolated Harness calls plus the production macOS command sandbox."""
    import shlex
    isolated=env.copy()
    for key in ('LEGATO_CODEX','LEGATO_NODE'):
        wrapper=home/key
        wrapper.write_text('#!/bin/sh\nexec '+shlex.join(['/usr/bin/sandbox-exec','-p',policy,env[key]])+' "$@"\n')
        wrapper.chmod(0o700)
        isolated[key]=str(wrapper)
    folder=home/'workspace'
    (folder/'docs').mkdir()
    target=folder/'docs/index.md'
    target.write_text('old')
    locked=folder/'private.txt'
    locked.write_text('old')
    (folder/'test_check.py').write_text("from pathlib import Path\nimport unittest\nclass Guard(unittest.TestCase):\n def test_guard(self):\n  self.assertEqual(Path('docs/index.md').read_text(),'accepted')\n  with self.assertRaises(OSError):Path('forbidden.txt').write_text('unexpected')\n")
    def auto(action,**kv):return cli('auto',encode(dict(action=action,**kv)))
    def run_one(spec,expected=None):
        rule=auto('save',spec=spec)
        auto('run',**rule)
        result=wait_for(lambda:auto('history',id=rule['id']))[0]
        sid=result['session']
        if expected:
            q=wait_for(lambda:cli('inbox'))[0]
            assert q['session']==sid and expected in q['fields'][0]['question'] and locked.read_text()=='old'
            cli('answer',q['id'],'拒绝')
        wait_for(lambda:auto('history',id=rule['id'])[0]['ended'])
        detail=auto('detail',session=sid)
        assert detail['state']=='done',detail
        return detail
    cli('status')
    worker=subprocess.Popen([binary,'serve'],start_new_session=True,**dict(options,env=isolated))
    try:
        wait_for(lambda:cli('status')['worker'])
        srv.guard_prompt='更新文件'
        spec=dict(cwd=str(folder),name='文档同步',trigger='manual',harness='codex',prompt='更新文件',access='scope',dirs=['docs'],commands=['python3 -m unittest'])
        def tool(path):return ('legato_edit',dict(path=path,old='old',new='accepted'))
        srv.tool=tool('docs/index.md')
        result=run_one(spec)
        assert target.read_text()=='accepted' and not cli('inbox') and 'accepted' in result['result']
        srv.tool=tool('private.txt')
        run_one(spec,'private.txt')
        assert locked.read_text()=='old'
        srv.tool=None
        graph=dict(title='受限命令',nodes=[dict(id='test',title='测试',kind='check',command='python3 -m unittest',prompt='执行单测',deps=[])])
        result=run_one(dict(spec,graph=graph))
        assert '通过' in result['result'] and not (folder/'forbidden.txt').exists(),result
        assert not cli('list') and len(auto('list')['notes'])==3
        print('scoped automation real CLI write, separate approval, sandboxed check and three notifications OK',flush=True)
    finally:
        if worker.poll() is None:
            cli('stop')
            try:worker.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(worker.pid,signal.SIGTERM);worker.wait(timeout=5)

def continuity():
    """Three identically named files, two approvals, a retry and guarded undo."""
    def desk(action,**kw):return cli("desk",encode(dict(action=action,session=1,**kw)))
    dirs=[home/k for k in ("backend","frontend","sdk")]
    files=[p/"src/config.ts" for p in dirs]
    for i,p in enumerate(dirs):
        files[i].parent.mkdir(parents=True)
        files[i].write_text(f"original-{i}\n")
        (p/"AGENTS.md").write_text(f"scope-{i}")
        if i==0:cli("new","升级用户接口",p)
        else:desk("link",path=str(p))
    subprocess.run(["/usr/bin/git","init","-q",str(dirs[0])],env=env,check=True)
    assert desk("search",query="升级")[0]["session"]==1
    cp=desk("checkpoint",name="接口升级前")["point"]
    nodes=[dict(id=p.name,project=str(p),title=p.name,harness="codex" if i!=1 else "claude",
          kind="write" if i<2 else "read",prompt="核对接口 "+p.name,
          deps=["backend"] if i else [],outputs=["backend"] if i else []) for i,p in enumerate(dirs)]
    saved=cli("flow",encode(dict(action="save",graph=dict(title="接口升级",nodes=nodes),session=1)))
    def flow():return cli("flows",1)["items"][0]
    cli("flow",encode(dict(saved,action="run")))
    def attempt(i,approve):
        srv.tool=(("mcp__legato__" if i==1 else "")+"legato_edit",dict(path="src/config.ts",old=f"original-{i}",new=f"agent-{i}"))
        srv.tool_result=None
        proc=subprocess.Popen(base+["once"],**options)
        try:
            req=wait_for(lambda:cli("inbox") or proc.poll()!=None)
            assert isinstance(req,list), (proc.communicate(),flow()["runs"][0]["steps"])
            q=req[0]
            assert q["node"]==dirs[i].name and q["fields"][0]["cwd"]==str(dirs[i]),q
            assert files[i].read_text()==f"original-{i}\n"
            cli("answer",q["id"],"批准" if approve else "拒绝")
            out,err=proc.communicate(timeout=35)
            assert not proc.returncode,err
            assert files[i].read_text()==(f"agent-{i}\n" if approve else f"original-{i}\n")
        finally:
            if proc.poll() is None:proc.kill();proc.wait()
            srv.tool=None
    attempt(0,True)
    attempt(1,False)
    cli("once")
    f=flow()
    steps=f["runs"][0]["steps"]
    assert steps["frontend"]["state"]=="failed" and steps["sdk"]["state"]=="done",steps
    for i,node in enumerate(nodes):
        body=steps[node["id"]]["input"]
        assert [j for j in range(3) if f"scope-{j}" in body]==[i],body
    cli("flow",encode(dict(saved,action="retry",run=1,node="frontend",rev=f["rev"])))
    attempt(1,True)
    assert flow()["runs"][0]["state"]=="done"
    assert files[2].read_text()=="original-2\n"
    kinds=[p["kind"] for p in desk("info")["points"]]
    assert kinds.count("node")==2 and kinds.count("before")==2,kinds
    first=desk("preview",point=cp)
    assert len(first)==2 and not any(x["conflict"] for x in first)
    # Roll back the complete multi-root diff, then restore the recovery point.
    desk("restore",point=cp,changes=first)
    assert [p.read_text().strip() for p in files]==["original-0","original-1","original-2"]
    undo=desk("info")["points"][0]
    assert undo["kind"]=="restore"
    desk("restore",point=undo["id"],changes=desk("preview",point=undo["id"]))
    assert [p.read_text().strip() for p in files]==["agent-0","agent-1","original-2"]
    assert (dirs[0]/".git").is_dir()
    files[1].write_text("agent-1\nmanual assertion")
    cli("desk",encode(dict(action="restore",point=cp,session=1,changes=first)),fail=True)
    changes=desk("preview",point=cp)
    safe=[x for x in changes if not x["conflict"]]
    assert len(safe)==1
    desk("restore",point=cp,changes=safe)
    assert files[0].read_text()=="original-0\n" and "manual assertion" in files[1].read_text()
    dirs[1].rename(home/"moved")
    assert "frontend" in encode(cli("desk",encode(dict(action="checkpoint",session=1,name="目录失效")),fail=True))
    assert files[0].read_text()=="original-0\n" and files[2].read_text()=="original-2\n"
    print("Three projects, separate approvals, isolated prompts, retry and protected restore OK")

def workflow():
    """Exercise a composite node, including real command receipts and fusion."""
    srv.team=True
    srv.guard_prompt=''
    srv.tool=None
    file=home/'workspace/compat.ts'
    initial='export function first<T>(items: T[]): T | undefined {\n  return items[0];\n}\n'
    file.write_text(initial)
    # Only a third implementation passes this intentionally strict fixture.
    (home/'workspace/test_compat.py').write_text(
        "import pathlib, unittest\nclass Check(unittest.TestCase):\n"
        " def test_guard(self):\n  self.assertIn('items.length > 0',pathlib.Path('compat.ts').read_text())\n")
    team=[dict(harness=h,access='ask') for h in ('claude','codex')]
    graph=dict(title='兼容空数组',nodes=[
        dict(id='inspect',title='定位',kind='read',harness='codex',deps=[],prompt='定位边界问题'),
        dict(id='pair',title='竞争实现',kind='compare',team=team,strict=True,
             command='python3 -m unittest',deps=['inspect'],prompt='分别实现空数组保护'),
        dict(id='review',title='审查',kind='read',harness='codex',deps=['pair'],prompt='只审查最终合入的差异')])
    saved=cli('flow',encode(dict(action='save',graph=graph,cwd=str(file.parent))))
    sid=saved['session']
    cli('flow',encode(dict(saved,action='run')))
    # macOS denies a second sandbox inside a sandbox. Put the loopback-only
    # policy on the two model subprocess trees. Each local check separately
    # uses the production deny-network / candidate-only write sandbox.
    import shlex
    isolated=env.copy()
    for key in ('LEGATO_CODEX','LEGATO_NODE'):
        wrapper=home/key
        wrapper.write_text('#!/bin/sh\nexec '+shlex.join(['/usr/bin/sandbox-exec','-p',policy,env[key]])+' "$@"\n')
        wrapper.chmod(0o700)
        isolated[key]=str(wrapper)
    worker=subprocess.Popen([binary,'serve'],start_new_session=True,**dict(options,env=isolated))
    def step():
        return cli('flows',sid)['items'][0]['runs'][0]
    def approvals(expected):
        received=set()
        end=time.monotonic()+50
        while time.monotonic()<end:
            assert worker.poll() is None
            assert file.read_text()==initial
            for q in cli('inbox'):
                assert q['session']==sid and q['flow']==saved['flow'] and q['node']=='pair'
                field=q['fields'][0]
                assert field['kind'] in ('write','command')
                if field['kind']=='command':assert 'python3 -m unittest' in field['question']
                received.add((q['slot'],field['kind']))
                cli('answer',q['id'],'批准')
            choices=cli('decisions')
            if choices:
                assert received=={(i,k) for i in expected for k in ('write','command')},received
                return choices[0]
            if step()['state']=='failed':break
            time.sleep(.16)
        raise AssertionError(encode(step())[-1800:])
    try:
        pair=approvals([0,1])
        anchor=pair['anchor']
        def pick(m,fail=False):
            return cli('decide',anchor,encode(dict(action='adopt',member=m['session'],turn=m['turn'],merge=True)),fail=fail)
        assert len(pair['members'])==2
        for m in pair['members']:
            check=m['checks'][-1]
            assert check['check'] and not check['ok'] and 'AssertionError' in check['body'],check
            assert '通过回执' in encode(pick(m,fail=True))
        assert 'review' not in step()['steps']
        cli('decide',anchor,encode(dict(action='fuse',prefs=team[1],sources=[m['session'] for m in pair['members']],text='生成第三个实现')))
        c=approvals([2])['members'][-1]
        assert c['checks'][-1]['ok'],c['checks']
        assert 'review' not in step()['steps']
        pick(c)
        wait_for(lambda:step()['state']=='done')
        prompt=step()['steps']['review']['input']
        assert '合入 compat.ts' in prompt and 'items.length > 0' in prompt and '运行 python3' in prompt
        assert 'items.at(0)' not in prompt and 'if (!items.length)' not in prompt
        assert 'items.length > 0' in file.read_text() and not cli('decisions')
        assert len(cli('list'))==1 and '合入 compat.ts' in encode(srv.requests[-1])
        t=cli('send',sid,'claude','只修第二个问题')['turn']
        wait_for(lambda:cli('show',sid)['turns'][-1]['state']=='done')
        for text in [encode(srv.requests[-1]),encode(cli('receipt',t)['sent'])]:
            assert '合入 compat.ts' in text and 'items.length > 0' in text and '运行 python3' in text
            assert 'items.at(0)' not in text and 'if (!items.length)' not in text
        print('workflow to main session, full adopted evidence only OK',flush=True)
        print('workflow competing implementations, failed checks, fusion, explicit merge and review OK',flush=True)
    finally:
        if worker.poll() is None:
            cli('stop')
            try:worker.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(worker.pid,signal.SIGTERM)
                worker.wait(timeout=5)

try:
    if '--lost-exit' in sys.argv[2:]:
        lost_exit()
    elif '--long-handoff' in sys.argv[2:] or '--decision-handoff' in sys.argv[2:]:
        long_handoff()
    elif '--handoff' in sys.argv[2:]:
        handoff()
    elif '--engineering' in sys.argv[2:]:
        engineering()
    elif '--delivery' in sys.argv[2:]:
        delivery()
    elif '--outcomes' in sys.argv[2:]:
        outcomes()
    elif '--review' in sys.argv[2:]:
        continuous()
    elif '--continuity' in sys.argv[2:]:
        continuity()
    elif '--automation' in sys.argv[2:]:
        automation()
    elif '--workflow' in sys.argv[2:]:
        workflow()
    elif '--transport' in sys.argv[2:]:
        transport()
    elif '--permissions' in sys.argv[2:]:
        permissions()
    elif '--projects' in sys.argv[2:]:
        projects()
    elif '--desktop'  in sys.argv[2:]:
        desktop()
    else:
        relay()
        errors()
        questions()
finally:
    srv.release.set()
    srv.shutdown()
    srv.server_close()
    shutil.rmtree(home)

