"""Two local command approvals in one session must route by task, not by session."""
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid

from outcome_ui import create

tests = Path(__file__).resolve().parent
repo = tests.parents[1]
rt = Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory(prefix='legato-checks-') as tmp:
    base = Path(tmp).resolve()
    store, project = base / 'store', base / 'project'
    env = dict(os.environ, LEGATO_HOME=str(store), LEGATO_RUNTIME=str(rt),
               CODEX_HOME=str(base/'codex'), CLAUDE_CONFIG_DIR=str(base/'claude'))
    cli = create(rt, env, project)
    with sqlite3.connect(store/'legato.sqlite3') as db:
        db.execute("""INSERT INTO turns(session,client_key,harness,prompt,state)
                      VALUES(1,'second','claude','Check compatibility','done')""")
        db.execute("""INSERT INTO messages(turn,role,body)
                      VALUES(2,'user','Check compatibility'),(2,'assistant','Check the second task.')""")
    db.close()

    def outcome(turn, op, **extra):
        return cli('outcome', json.dumps(dict(session=1, turn=turn, action=op, **extra)))

    def pending(count):
        end = time.monotonic() + 20
        while time.monotonic() < end:
            questions = cli('inbox')
            if len(questions) == count:
                return questions
            time.sleep(.15)
        raise RuntimeError('Expected %s pending checks' % count)

    case = repo / ('Fixture-' + uuid.uuid4().hex[:10] + '.test.tsx')
    proc = subprocess.Popen([rt, 'serve'], cwd=project, env=env, stdout=subprocess.DEVNULL)
    try:
        for turn in (1, 2):
            outcome(turn, 'add', revision=0, title='Check task %s' % turn)
            item = outcome(turn, 'view')['items'][0]['id']
            outcome(turn, 'check', item=item, command='python3 -m unittest', revision=1)
            assert pending(turn)[-1]['task'] == turn
        case.write_text((tests/'mac-outcome-inbox.tsx.in').read_text().replace(
            'SHOTS', json.dumps(env.get('LEGATO_TEST_SHOTS', ''))))
        subprocess.run(['nsh', 'test', '--target', 'macos', case.name],
                       cwd=repo, env=env, check=True, timeout=600)
        assert pending(1)[0]['task'] == 1
    finally:
        case.unlink(missing_ok=True)
        for q in cli('inbox'):
            cli('cancel', q['turn'])
        cli('stop')
        proc.wait(timeout=15)
