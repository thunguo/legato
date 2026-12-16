"""Exercise Codex app-server and a local MCP server. No account, production DB or remote model."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import uuid

from fixture import codex_args, encode, fixture


def server(output, form):
    schema = {"type": "object", "properties": {}}
    for line in sys.stdin:
        msg = json.loads(line)
        method = msg.get("method")
        if "id" not in msg:
            continue
        if method == "initialize":
            result = dict(protocolVersion=msg["params"]["protocolVersion"], capabilities={"tools": {}},
                          serverInfo={"name": "demo", "version": "1.0"})
        elif method == "tools/list":
            result = {"tools": [dict(name="probe", description="Test confirmation", inputSchema=schema, annotations={"readOnlyHint": True})]}
        elif method == "tools/call":
            if form:
                schema = dict(type="object", required=["count", "enabled"], properties={
                    "count": dict(type="integer", minimum=0), "enabled": dict(type="boolean")})
            print(encode(dict(jsonrpc="2.0", id=991, method="elicitation/create", params=dict(
                mode="form", message="Allow the test window?", requestedSchema=schema))), flush=True)
            reply = next(json.loads(row) for row in sys.stdin if json.loads(row).get("id") == 991)
            action = reply.get("result", {}).get("action", "error")
            if form and reply["result"].get("content") != {"count": 0, "enabled": False}:
                action = "wrong fields"
            output.write_text(action)
            result = {"content": [{"type": "text", "text": action}]}
        else:
            result = {}
        print(encode(dict(jsonrpc="2.0", id=msg["id"], result=result)), flush=True)


def setup(home, srv, form=False):
    codex = home / ".codex"
    codex.mkdir()
    (codex / "config.toml").write_text("\n".join(codex_args(srv.server_port)[1:-1:2]) +
        f'\n[mcp_servers.demo]\ncommand={encode(sys.executable)}\nargs={encode([str(Path(__file__).resolve()), "server", str(home / "action"), str(form)])}\n')
    env = dict(PATH=os.environ['PATH'], HOME=str(home), CODEX_HOME=str(codex),
               LEGATO_HOME=str(home / "runtime"), LEGATO_CODEX=os.getenv('LEGATO_CODEX') or shutil.which('codex'),
               NO_PROXY='127.0.0.1,localhost', LANG='en_US.UTF-8')
    return dict(cwd=home, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def run(binary, home, options, action, mode, form=False):
    def call(*args, fail=False):
        r = subprocess.run([binary, *map(str, args)], timeout=15, **options)
        assert bool(r.returncode) == fail, (args[0], r.stderr[:200])
        if not fail:
            return json.loads(r.stdout)
    marker = "Test-" + uuid.uuid4().hex[:10]
    project = home / "project"
    project.mkdir()
    sid = call("new", marker, project)["session"]
    flags = ["--plan"] if mode == "plan" else ["--access", mode]
    call("send", sid, "codex", "probe", *flags)
    with subprocess.Popen([binary, "once"], **options) as worker:
        deadline = time.monotonic() + 30
        try:
            while worker.poll() is None and time.monotonic() < deadline:
                if requests := call("inbox"):
                    assert mode != "plan", "unexpected plan-mode authorization"
                    q = requests[0]["id"]
                    call("answer", q, "同意", fail=True)
                    if "--ui" in sys.argv and (mode == "ask" or form):
                        desktop(home, binary, marker, form)
                    else:
                        content = {"count": 0, "enabled": False} if form else {}
                        call("answer", q, encode(dict(action=action, content=content if action == "accept" else None)))
                    break
                time.sleep(.1)
            out, err = worker.communicate(timeout=10)
            assert not worker.returncode, err[:150]
        finally:
            if worker.poll() is None:
                worker.kill()
    doc = json.loads(out)
    result = home / 'action'
    got = result.read_text() if result.exists() else 'no request'
    print(mode, action, '=>', got, doc['turns'][-1]['state'], flush=True)
    assert got == action and doc['turns'][-1]['state'] == 'done'
    assert not call("inbox") and [m['role'] for m in doc['messages']] == ['user','assistant']
    assert any(e['kind']=='interaction' for e in doc['activity'])


def desktop(home, binary, marker, form):
    root = Path(__file__).resolve().parents[2]
    case = root / (marker + ".test.tsx")
    try:
        case.write_text(Path(__file__).with_name("mac-interaction.tsx.in").read_text().replace("MARKER", marker).replace("IS_FORM", str(form).lower()))
        env = dict(os.environ, LEGATO_HOME=str(home / "runtime"), LEGATO_RUNTIME=binary)
        subprocess.run(["nsh", "test", "--target", "macos", case.name], cwd=root, env=env, check=True, timeout=600)
    finally:
        case.unlink(missing_ok=True)


if __name__ == '__main__':
    if sys.argv[1] == 'server':
        server(Path(sys.argv[2]), sys.argv[3] == "True")
    else:
        srv = fixture()
        srv.tool = ("probe", {}, "mcp__demo")
        binary = str(Path(sys.argv[1]).resolve())
        try:
            for mode, action in [("read", "accept"), ("ask", "decline"), ("auto", "cancel"),
                                 ("full", "accept"), ("plan", "decline")]:
                with tempfile.TemporaryDirectory() as d:
                    home = Path(d).resolve()
                    form = mode == "full"
                    run(binary, home, setup(home, srv, form), action, mode, form)
        finally:
            srv.shutdown()
            srv.server_close()
