"""Exercise 0.15.0 to 0.15.1 upgrades in isolated stores without a worker."""
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

from outcome_ui import create

if not __debug__ or len(sys.argv) != 3:
    raise SystemExit('Pass the 0.15.0 and 0.15.1 runtime executables')
old, new = (Path(v).resolve(strict=True) for v in sys.argv[1:])


def check(base, ambiguous):
    home, project = base / 'data', base / 'project'
    env = dict(os.environ, LEGATO_HOME=str(home))
    cli = create(old, env, project)
    file = home / 'legato.sqlite3'

    def request(op, **kw):
        return json.dumps(dict(session=1, turn=1, action=op, **kw))

    cli('outcome', request('add', revision=0, title='Keep marker'))
    item = cli('outcome', request('view'))['items'][0]['id']
    cli('outcome', request('sign', revision=1, item=item, note='Manual evidence'))
    cli('changes', request('seen', path='login.py', written=1, value=True))
    cli('changes', request('note', path='login.py', written=1, body='Why?', line=3))
    # Reproduce the missing link in an old parallel result. A second match
    # must prevent recovery, even if both checkpoints list the same paths.
    with sqlite3.connect(file) as db:
        assert db.execute('pragma user_version').fetchone() == (14,)
        db.execute("INSERT INTO sessions(title,cwd) VALUES('A',?)", [str(project)])
        db.execute("""INSERT INTO rounds(anchor,parent,mode,state,token,meta,picked)
                      VALUES(1,1,'compare','done','example','{}',2)""")
        db.execute("INSERT INTO members VALUES(2,1,0,'candidate','{}')")
        db.execute("UPDATE points SET title='合入前',turn=NULL,seq=2 WHERE id=1")
        if ambiguous:
            db.execute("""INSERT INTO points(session,seq,title,kind,turn,roots,skipped)
                          SELECT session,seq,title,kind,turn,roots,skipped FROM points WHERE id=1""")
            db.execute("""INSERT INTO writes(root,path,prior,after,point)
                          SELECT root,path,prior,after,last_insert_rowid() FROM writes WHERE point=1""")
        protected = ['messages', 'turns', 'writes', 'outcomes', 'outcome_log',
                     'outcome_signoffs', 'diff_notes', 'diff_marks', 'questions']

        def records(conn):
            return [conn.execute('SELECT * FROM ' + table + ' ORDER BY rowid').fetchall()
                    for table in protected]

        original = records(db)
    db.close()
    before = (project / 'login.py').read_bytes()
    for _ in range(2):
        payload = subprocess.check_output([new, 'changes', request('index', scope='turn')],
                                          cwd=project, env=env)
        entries = json.loads(payload)['entries']
        assert len(entries) == (0 if ambiguous else 1)
    backup, = home.glob('before-v0151-*.sqlite3')
    for name, version in [(backup, 14), (file, 15)]:
        with sqlite3.connect(name) as db:
            assert db.execute('pragma user_version').fetchone() == (version,)
            assert db.execute('pragma integrity_check').fetchone() == ('ok',)
            assert not db.execute('pragma foreign_key_check').fetchall()
            assert records(db) == original
            assert db.execute('SELECT turn FROM points WHERE id=1').fetchone() == (
                None if ambiguous or version == 14 else 1,)
        db.close()
    assert (project / 'login.py').read_bytes() == before


for duplicate in (False, True):
    with tempfile.TemporaryDirectory(prefix='legato-patch-') as tmp:
        check(Path(tmp).resolve(), duplicate)
print('0.15.0 -> 0.15.1: isolated backup, unique and ambiguous merges, notes and signoffs preserved')
