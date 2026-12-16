"""Background-only native check. Does not send messages or touch real sessions."""
from pathlib import Path
import json,os,sqlite3,subprocess,sys,tempfile,uuid
here=Path(__file__).resolve().parent
root=here.parents[1]
count=int(sys.argv[2]) if len(sys.argv)>2 else 100
assert 100<=count<=10000
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp).resolve()
    binary=Path(sys.argv[1]).resolve()
    env=dict(os.environ,LEGATO_HOME=str(home/'store'),LEGATO_RUNTIME=str(binary))
    marker='Fixture-'+uuid.uuid4().hex[:10]
    for s in [marker,"草稿"]:
        subprocess.run([binary,'new',s],env=env,check=True,capture_output=True)
    with sqlite3.connect(home/'store/legato.sqlite3') as db:
        for i in range(1,count+1):
            prompt=f'第 {i} 轮，检查旧接口兼容性'
            reply='## 登录回归\n\n保留旧客户端。\n\n| 项目 | 结果 |\n|---|---|\n|兼容性|通过|\n\n```ts\nconst version = 3;\n```'
            if i in (2,count-3):reply+='\n\nSYLVAN-74'
            db.execute("INSERT INTO turns(session,client_key,harness,prompt,state) VALUES(1,?,'codex',?,'done')",(str(i),prompt))
            db.executemany('INSERT INTO messages(turn,role,body) VALUES(?,?,?)',[(i,'user',prompt),(i,'assistant',reply)])
    ts=root/(marker+'.test.tsx')
    try:
        ts.write_text((here/'mac-history.tsx.in').read_text().replace('MARKER',marker).replace('visible(100)',f'visible({count})').replace('visible(97)',f'visible({count-3})').replace('SHOTS',json.dumps(os.environ.get('LEGATO_TEST_SHOTS',''))))
        subprocess.run(['nsh','-v','test','--target','macos',ts.name],cwd=root,env=env,check=True)
    finally:
        ts.unlink(missing_ok=True)
