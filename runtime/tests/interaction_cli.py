"""Offline app-server transcript tests. No real credentials or external tools."""
import json
import os
from pathlib import Path
import shlex
import sqlite3
import subprocess
import sys
import tempfile
import time

MCP = "mcpServer/elicitation/request"
INPUT = "item/tool/requestUserInput"
THREAD = "test-thread"
TURN = "active"
MARKER = "synthetic-sensitive-value"


def emit(**frame):
    print(json.dumps(dict(jsonrpc="2.0", **frame)), flush=True)


def receive():
    return json.loads(input())


def request(method, id, **params):
    emit(id=id, method=method, params=dict(threadId=THREAD, turnId=TURN) | params)


def resolved(id):
    emit(method="serverRequest/resolved", params=dict(threadId=THREAD, requestId=id))


def check(value):
    if not value:
        raise RuntimeError("unexpected client frame")


def handshake():
    for method, response in [("initialize", {}), ("initialized", None),
                             ("config/read", {"config": {"model_provider": "test"}}),
                             ("thread/start", {"thread": {"id": THREAD}, "model": "fixture"})]:
        frame = receive()
        check(frame["method"] == method)
        if method == "thread/start":
            params = frame["params"]
            check(params["sandbox"] == "read-only")
            check(params["approvalPolicy"] == {"granular": dict(
                mcp_elicitations=True, sandbox_approval=False, request_permissions=False,
                skill_approval=False, rules=False)})
            response["approvalPolicy"] = params["approvalPolicy"]
        if response is not None:
            emit(id=frame["id"], result=response)
    frame = receive()
    check(frame["method"] == "turn/start")
    return frame["id"]


def server():
    rpc = handshake()
    simple = dict(mode="form", serverName="demo", message="Allow test?",
                  requestedSchema=dict(type="object", properties={}))
    scenario = os.environ.get("LEGATO_SCENARIO")
    if scenario:
        emit(id=rpc, result={"turn": {"id": TURN}})
        request(MCP, 1, **simple)
        if scenario == "conflict":
            request(INPUT, 1, questions=[dict(id="x", question="Which?")])
            return
        frame = receive()
        check(frame["method"] == "turn/interrupt" and frame["params"] == dict(threadId=THREAD, turnId=TURN))
        if scenario == "interrupt":
            emit(method="turn/completed", params=dict(threadId=THREAD, turn={"status":"interrupted","id":TURN}))
        return
    # An early frame, a retransmission, and an unrelated thread.
    request(MCP, 1, **simple)
    emit(id=rpc, result={"turn": {"id": TURN}})
    request(MCP, 1, **simple)
    request(MCP, 12, threadId="wrong", **simple)
    check(receive()["result"]["action"] == "decline")
    request(MCP, "1", turnId=None, **simple)
    request(INPUT, 2, isBlocking=False, questions=[dict(id="choice", question="Which?")])
    for _ in range(140):
        emit(method="item/agentMessage/delta", params={"threadId": THREAD, "turnId": TURN, "delta": "x"})
    first = receive()
    check(first["id"] == "1" and first["result"] == {"action": "decline", "content": None})
    resolved("1")
    second = receive()
    check(second["id"] == 1 and second["result"] == {"action": "accept", "content": {}})
    resolved(1)
    third = receive()
    check(third["id"] == 2 and third["result"]["answers"]["choice"]["answers"] == ["keep"])
    resolved(2)
    request(INPUT, 3, questions=[dict(id="x", question="one"),
                                 dict(id="y", question=MARKER, isSecret=True)])
    check("error" in receive())
    request(MCP, 4, mode="url", serverName="demo", url=MARKER)
    check(receive()["result"]["action"] == "decline")
    request(MCP, 5, **simple)
    resolved(5)
    request("item/tool/call", 6, tool="legato_edit", arguments=dict(path="example",old="before",new="after"))
    # Session checklist updates must not block behind a pending project approval.
    steps = [dict(step="review", status="inProgress")]
    request("item/tool/call", 60, tool="legato_tasks", arguments=dict(steps=json.dumps(steps)))
    progress = receive()
    check(progress["id"] == 60 and progress["result"]["success"] is True)
    resolved(60)
    request(MCP, 7, **simple)
    cancel = receive()
    check(cancel["id"] == 7 and cancel["result"] == {"action": "cancel", "content": None})
    resolved(7)
    result = receive()
    check(result["id"] == 6 and result["result"]["success"] is True)
    resolved(6)
    request(INPUT, 8, isBlocking=False, questions=[dict(id="skip", question="Later?")])
    emit(method="item/completed", params=dict(threadId=THREAD,turnId=TURN,
        item=dict(type="mcpToolCall",status="completed",server="demo",tool="probe",result={"content": MARKER})))
    emit(method="item/completed", params=dict(threadId=THREAD,turnId=TURN,
         item=dict(type="agentMessage",text="finished")))
    emit(method="turn/completed", params=dict(threadId=THREAD,turn={"status":"completed","id":TURN}))


def run(binary, home, scenario):
    wrapper = home / "codex"
    wrapper.write_text("#!/bin/sh\nexec " + shlex.join([sys.executable, str(Path(__file__).resolve()), "app-server"]) + "\n")
    wrapper.chmod(0o700)
    tmp = home / "db"
    env = dict(os.environ, LEGATO_CODEX=str(wrapper), LEGATO_HOME=str(tmp))
    env["LEGATO_SCENARIO"] = scenario
    project = home / "project"
    project.mkdir()
    (project / "example").write_text("before")

    def cli(*args, fail=False):
        r = subprocess.run([binary, *map(str,args)], env=env, capture_output=True, text=True, timeout=10)
        assert bool(r.returncode)==fail, (args[0],r.stderr[:240])
        return json.loads(r.stderr if fail else r.stdout)

    sid = cli("new","interactions",project)["session"]
    cli("send",sid,"codex","test","--access","ask")
    worker = subprocess.Popen([binary, "once"], env=env, stdout=subprocess.PIPE, text=True)
    db = sqlite3.connect(tmp / "legato.sqlite3")
    def wait_for(ids, state):
        for _ in range(130):
            inbox = cli("inbox")
            if [q["id"] for q in inbox]==ids and cli("show",sid)["turns"][0]["state"]==state:
                return
            if worker.poll() is not None:
                break
            time.sleep(.035)
        raise AssertionError((ids, inbox, cli("show",sid)["turns"][0]["error"]))
    try:
        if scenario:
            if scenario != "conflict":
                wait_for([1], "waiting")
                cli("cancel", 1)
            out = json.loads(worker.communicate(timeout=10)[0])
            turn = out["turns"][0]
            assert turn["state"] == ("cancelled" if scenario == "interrupt" else "unknown"), turn
            assert not cli("inbox")
            cli("answer",1,'{"action":"accept","content":{}}',fail=True)
            assert db.execute("SELECT state,answer FROM questions").fetchone() == ("expired", None)
            if scenario == "conflict":
                assert "编号冲突" in turn["error"]
            assert cli("once")["idle"]
            print(scenario, turn["state"], "no stale submission or replay OK")
            return
        wait_for([1,2,3], "waiting")
        cli("answer",2,"同意",fail=True)
        cli("answer",2,'{"action":"decline","content":null}')
        cli("answer",2,'{"action":"accept","content":{}}',fail=True)
        wait_for([1,3],"waiting")
        for _ in range(100):
            if db.execute("SELECT state FROM questions WHERE id=2").fetchone()[0]=="forwarded": break
            time.sleep(.01)
        cli("answer",1,'{"action":"accept","content":{}}')
        wait_for([3],"running")
        cli("answer",3,"keep")
        wait_for([5,6],"waiting")
        cli("answer",4,'{"action":"accept","content":{}}',fail=True)
        cli("answer",6,'{"action":"cancel","content":null}')
        wait_for([5],"waiting")
        for _ in range(100):
            if db.execute("SELECT state FROM questions WHERE id=6").fetchone()[0]=="forwarded": break
            time.sleep(.01)
        cli("answer",5,"批准")
        out = json.loads(worker.communicate(timeout=12)[0])
        assert out["turns"][0]["state"]=="done",out["turns"]
        task, = out["tasks"]["items"]
        assert (task["step"], task["status"]) == ("review", "inProgress")
        assert (project/"example").read_text()=="after"
        assert [m["role"] for m in out["messages"]]==["user","question","answer","tool","assistant"]
        assert all("Allow test?" not in m["body"] for m in out["messages"])
        assert [r[0] for r in db.execute("SELECT state FROM questions ORDER BY id")]==[
            "closed","closed","closed","expired","closed","closed","expired"]
        assert db.execute("SELECT count(*) FROM events WHERE kind='delta'").fetchone()[0]==140
        assert not cli("inbox")
        assert all(MARKER.encode() not in f.read_bytes() for f in tmp.glob("legato.sqlite3*"))
        print("early requests, typed IDs, concurrency, withdrawal, local edit, privacy and archive OK")
    finally:
        db.close()
        if worker.poll() is None:
            worker.kill()
            worker.wait()


if __name__=="__main__":
    if sys.argv[1]=="app-server":
        server()
    else:
        for scenario in ["", "interrupt", "disconnect", "conflict"]:
            with tempfile.TemporaryDirectory() as path:
                run(str(Path(sys.argv[1]).resolve()), Path(path).resolve(), scenario)
