"""Isolated native Git and PTY smoke test, no network or real user repository."""
import os,sys,subprocess,json,tempfile,uuid
from pathlib import Path
here=Path(__file__).resolve().parent
binary=Path(sys.argv[1]).resolve()
root=here.parents[1]
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp).resolve()
    project=home/'LegatoDemo'
    project.mkdir()
    env=dict(os.environ,LEGATO_HOME=str(home/'store'),LEGATO_RUNTIME=str(binary),GIT_CONFIG_GLOBAL=os.devnull)
    def git(*args):
        return subprocess.check_output(['git',*args],env=env,cwd=project,text=True)
    git('init','-q','-b','main')
    git('config','user.name','Legato QA')
    git('config','user.email','qa@example.invalid')
    path=project/'profile.ts'
    path.write_text("export function displayName(user: Profile) {\n  return user.displayName;\n}\n")
    git('add','profile.ts')
    git('commit','-qm','显示用户名称')
    path.write_text("export function displayName(user: Profile) {\n  return user.displayName ?? user.name;\n}\n")
    subprocess.check_output([binary,'new','兼容旧版客户端的显示名称',str(project)],env=env)
    f=root/('Fixture-'+uuid.uuid4().hex+'.test.tsx')
    try:
        f.write_text((here/'mac-delivery.tsx.in').read_text().replace('SHOTS',json.dumps(os.getenv('LEGATO_TEST_SHOTS',''))))
        subprocess.run(['nsh','-v','test','--target','macos',f.name],cwd=root,env=env,check=True)
    finally:
        f.unlink(missing_ok=True)
    assert git('show',':profile.ts')==path.read_text()
    assert git('rev-list','--count','HEAD').strip()=='1'
    print('Verified index and unchanged HEAD')
