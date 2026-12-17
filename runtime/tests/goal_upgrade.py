"""Verify an actual 0.16.1 or 0.17.x store can upgrade without inventing tasks or dispatches."""
import json, os, sqlite3, subprocess, sys, tempfile
from pathlib import Path
from outcome_ui import create

def test():
    old,new=map(lambda v: Path(v).resolve(),sys.argv[1:3])
    with tempfile.TemporaryDirectory(prefix='legato-goal-upgrade-') as tmp:
        root=Path(tmp).resolve()
        home=root/'data'
        env=dict(os.environ,LEGATO_HOME=str(home),CODEX_HOME=str(root/'codex'),CLAUDE_CONFIG_DIR=str(root/'claude'))
        project=root/'sample'
        cli=create(old,env,project)
        cli('outcome',json.dumps(dict(session=1,turn=1,action='add',revision=0,title='Keep legacy marker')))
        source=home/'legato.sqlite3'
        def read(path,version):
            assert path.is_file(), path
            with sqlite3.connect(path) as db:
                assert db.execute('pragma integrity_check').fetchone()==('ok',)
                assert db.execute('pragma user_version').fetchone()==(version,)
                return [db.execute('select * from '+table+' order by rowid').fetchall() for table in ('messages','turns','outcomes','writes')]
        with sqlite3.connect(source) as db:
            version,=db.execute("pragma user_version").fetchone()
        assert version in (15,16)
        initial=read(source,version)
        if version==16:
            saved=cli('goal',json.dumps(dict(action='create',session=1,title='Login',turns=[1])))
        pattern='before-v017-*.sqlite3' if version==15 else 'before-v018-*.sqlite3'
        def run(*args):
            return json.loads(subprocess.check_output([new,*args],env=env,cwd=project))
        task=run('show','1')['goals']
        backups=list(home.glob(pattern))
        if version==15:
            assert task['items']==[]
            backup,=backups
            assert read(backup,15)==read(source,17)==initial
            task=run('goal',json.dumps(dict(action='create',session=1,title='Login',turns=[1])))
        else:
            backup,=backups
            assert task==saved and read(backup,16)==initial
        assert task['items'][0]['reviews']==[1]
        assert task==run('show','1')['goals']
        assert read(source,17)==initial and list(home.glob(pattern))==backups
    print(f'schema {version} -> 17 verified backup policy, integrity, turn, messages, reviews, writes, zero replay, persisted task')

if __name__=="__main__":
    test()
