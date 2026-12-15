"""macOS, offline. Run with the path to legato-runtime [--desktop]."""
import json
import os
from pathlib import Path
import shlex
import subprocess as sp
import sys
import tempfile
import time
import uuid

here = Path(__file__).resolve()


def agent():
    def send(**kw):
        print(json.dumps(dict(jsonrpc="2.0", **kw)), flush=True)

    def request(method, **params):
        send(id="call1", method=method, params=dict(sessionId="abc", **params))
        return json.loads(input())

    for line in sys.stdin:
        v = json.loads(line)
        m = v.get('method')
        params = v.get('params', {})
        if m == "initialize":
            result = dict(protocolVersion=1, agentInfo=dict(name="Test", version="1.0"))
        elif m == "session/new":
            servers = [x["name"] for x in params["mcpServers"]]
            cwd = Path(params["cwd"])
            result = dict(sessionId="abc", models=dict(availableModels=[dict(modelId="local", name="Local")]))
        elif m == "session/prompt":
            text = params["prompt"][0]["text"]
            if "LEGATO_ROUTE_V1" in text:
                reply = json.dumps(dict(id=sys.argv[-1], reason='分类完成'))
            elif "offline-quota" in text and sys.argv[-1] == "alpha":
                send(id=v["id"], error=dict(code=-32003, message="quota"))
                continue
            elif "disconnect" in text:
                return
            elif "ask-read" in text:
                r = request("session/request_permission", toolCall=dict(kind="read",title="README"),
                            options=[dict(kind="allow_once",optionId="read1")])
                reply = r["result"]["outcome"].get("optionId","denied")
            elif "ask-write" in text:
                r = request("fs/write_text_file", path=str(cwd/"note.md"), content="after")
                reply = "wrote" if "result" in r else "denied"
            else:
                reply = "回声验证通过 " + sys.argv[-1] + (" historyOK" if "回声验证通过 alpha" in text else "")
                if "SKILL_007" in text:
                    reply += " skillOK"
                if "profile77" in text:
                    reply += " profileOK"
                reply += ' ' + ' '.join(servers)
            send(method="session/update",params=dict(sessionId="abc",
                 update=dict(sessionUpdate="agent_message_chunk", content=dict(type="text", text=reply))))
            result = dict(stopReason="end_turn", usage=dict(totalTokens=22))
        else:
            result = {}
        send(id=v['id'], result=result)


def pi_agent():
    for line in sys.stdin:
        cmd=json.loads(line)
        if cmd["type"]=="prompt":
            text="pi-received" if "回声验证通过 alpha" in cmd["message"] else "pi-new"
            print(json.dumps(dict(type="message_update",assistantMessageEvent=dict(type="text_delta",delta=text))))
            print(json.dumps(dict(type="agent_end")),flush=True)
        else:
            data=dict(models=[dict(provider="local",id="test",name="Test")],sessionId="test")
            print(json.dumps(dict(id=cmd["id"],type="response",success=True,data=data)),flush=True)


def run(home, binary):
    base = [binary,"--home",str(home/'store')]
    work = home/"project"
    work.mkdir()
    env = dict(HOME=str(home), LEGATO_HOME=str(home/'store'), LEGATO_LOOPBACK_ONLY="1",
               PATH="/usr/bin:/bin:/usr/sbin", LANG="en_US.UTF-8", TMPDIR=str(home))
    def cli(*args, fail=False):
        p = sp.run([*base,*map(str,args)], env=env, text=True,capture_output=True, timeout=25)
        assert bool(p.returncode)==fail,(args,p.stderr[:500])
        return json.loads(p.stdout) if not fail else p.stderr

    def hub(action,fail=False,**kw):
        return cli("hub", json.dumps(dict(action=action,**kw)),fail=fail)

    def apply(op,local=False,**args):
        v=dict(change=dict(op=op,**args),cwd=str(work) if local else "")
        pv=hub("preview",**v)
        return hub("apply",preview=pv,confirm=True,**v)

    def add(title,arg):
        i=hub("add",title=title,path="/usr/bin/python3",args=["-u",str(here),"--agent",arg])["id"]
        cap=hub("probe",id=i)
        assert cap["state"]=="ready" and cap["models"][0]["id"]=="local",cap
        return i

    def msg(s,h,text,answer=None,access="read"):
        turn=cli("send",s,h,text,"--access",access)["turn"]
        if answer:
            with sp.Popen([*base,"once"],env=env,text=True,stdout=sp.PIPE) as proc:
                for _ in range(120):
                    if (qs:=cli("inbox")):
                        if answer=="cancel":
                            cli("cancel",turn)
                        else:
                            cli("answer",qs[0]["id"],answer)
                        break
                    if proc.poll() is not None:
                        raise AssertionError(cli("show",s)["turns"][-1])
                    time.sleep(.04)
                else:
                    proc.kill()
                    raise AssertionError("no inbox")
                doc=json.loads(proc.communicate(timeout=12)[0])
        else:
            doc=cli("once")
        t=doc["turns"][-1]
        assert t["turn"]==turn
        return t,doc["messages"][-1]["body"] if doc["messages"] else ""

    assert len(hub("list")["agents"])==7
    a=add("Review Lab","alpha")
    b=add("Local Writer",a)
    skill=home/"review"/"SKILL.md"
    skill.parent.mkdir()
    skill.write_text("核对接口签名、默认行为和返回值，列出影响旧客户端的变化。\n以变更位置和复现步骤为证据。\nSKILL_007")
    if "--desktop" in sys.argv:
        desktop(home,base,env,cli,a,b,skill)
        return
    (home/".claude.json").write_text('{"mcpServers":{"server":{"env":{"KEY":"SECRET_NEVER_SHOW"}}}}')
    assert "SECRET_NEVER_SHOW" not in json.dumps(hub("settings"))
    change=dict(op="skill",name="review",targets=[a],path=str(skill))
    pre=hub("preview",change=change)
    skill.write_text("SKILL_007, v2")
    hub("apply",preview=pre,change=change,fail=True)
    apply(**change)
    pre=hub("preview",change=change)
    assert pre["conflicts"]
    hub("apply",preview=pre,change=change,fail=True)
    apply("skill",name="review",toggle=True)
    assert not hub("choices",harness=a)["skills"]
    hub("apply",preview=pre,change=change,confirm=True,fail=True)
    apply("undo")
    assert hub("choices",harness=a)["skills"]==["review"] and not hub("choices",harness=b)["skills"]
    apply("mcp",name="demo",targets=[b],path="/usr/bin/true",args=[])
    hub("preview",change=dict(op="mcp",name="pi",targets=["pi"],path="/usr/bin/true",args=[]),fail=True)
    sid=lambda:cli("new","测试",work)["session"]
    s=sid()
    t,body=msg(s,a,"first")
    assert t["state"]=="done" and "skillOK" in body and t["usage"]==22,(t,body)
    t,body=msg(s,b,"second",access="ask")
    assert t["state"]=="done" and "historyOK" in body and "skillOK" not in body and "demo" in body,(t,body)
    print("ACP, skill isolation, preview races, MCP delivery and handoff OK",flush=True)
    assert msg(sid(),a,"ask-read","批准")[1]=="read1"
    assert msg(sid(),a,"ask-read","拒绝")[1]=="denied"
    f=work/"note.md"
    f.write_text("before")
    assert msg(sid(),a,"ask-write",access="read")[1]=="denied" and f.read_text()=="before"
    assert msg(sid(),a,"ask-write","拒绝","ask")[1]=="denied" and f.read_text()=="before"
    assert msg(sid(),a,"ask-write","批准","ask")[1]=="wrote" and f.read_text()=="after"
    assert msg(sid(),a,"ask-read","cancel")[0]["state"] in ("unknown","cancelled")
    assert not cli("inbox")
    print("Approval, denial, workspace edit and cancellation OK",flush=True)
    apply("routing",preferred=a,classifier=b)
    apply("rule",name="review",target=b,local=True)
    assert hub("recommend",text="Review me",cwd=str(work))["id"]==b
    assert hub("recommend",text="other",cwd=str(work))["id"]==a
    assert msg(sid(),"auto","review me")[0]["harness"]==b
    before=cli("list")
    turn=hub("classify",text="review",cwd=str(work))["turn"]
    cli("once")
    rec=hub("classified",turn=turn)
    assert rec["id"]==a and rec["by"]==b and cli("list")==before,rec
    hub("preview",change=dict(op="routing",fallback=b),fail=True)
    assert msg(sid(),"auto","offline-quota")[0]["state"]=="failed"
    assert hub("recommend",text="test",cwd=str(work))["id"]!=a
    hub("probe",id=a)
    apply("routing",preferred=a,classifier=b,fallback=b,allowFallback=True)
    t,_=msg(sid(),"auto","offline-quota")
    assert t["state"]=="done" and t["harness"]==b,t
    hub("probe",id=a)
    t,_=msg(sid(),"auto","disconnect")
    assert t["state"]=="unknown" and t["harness"]==a,t
    apply("profile",name="Review",target=a,model="local",prompt="profile77",only=[])
    profile_session=sid()
    cli("send",profile_session,a,"profile test","--profile","Review")
    result=cli("once")
    assert "profileOK" in result["messages"][-1]["body"] and "skillOK" not in result["messages"][-1]["body"]
    def auto(action,**kw):
        return cli("auto",json.dumps(dict(action=action,**kw)))
    spec=dict(name="routine",harness=a,cwd=str(work),prompt="check",access="read",profile="Review",trigger="manual")
    rule=auto("save",spec=spec)
    auto("run",**rule)
    cli("once")
    record=auto("history",id=rule["id"])[0]
    assert "profileOK" in auto("detail",session=record["session"])["result"]
    fs=sid()
    graph=dict(title="test",nodes=[dict(id="x",kind="read",title="inspect",deps=[],prompt="review",harness=a,profile="Review")])
    saved=cli("flow",json.dumps(dict(action="save",session=fs,graph=graph)))
    cli("flow",json.dumps(dict(saved,action="run")))
    cli("once")
    flow=cli("flows",fs)["items"][0]
    assert "profileOK" in json.dumps(flow["runs"]),flow["runs"]
    pi=home/"pi"
    pi.write_text("#!/bin/sh\nexec "+shlex.join(["/usr/bin/python3","-u",str(here),"--pi"])+"\n")
    pi.chmod(0o700)
    env["LEGATO_PI"]=str(pi)
    assert hub("probe",id="pi")["state"]=="ready"
    assert msg(profile_session,"pi","check")[1]=="pi-received"
    print("Profiles in sessions, automation and workflow, Pi RPC handoff OK",flush=True)
    hub("remove",id=a)
    assert hub("recommend",text="test",cwd=str(work))["id"]!=a
    print("Routing, private classification, fallback, unknown and removal OK",flush=True)


def desktop(home,base,env,cli,a,b,skill):
    root = here.parents[2]
    launcher = home/"worker"
    launcher.write_text("#!/bin/sh\nexec "+shlex.join(["/usr/bin/env","-i",*[k+"="+v for k,v in env.items()],*base,"serve"])+"\n")
    launcher.chmod(0o700)
    app = dict(os.environ,LEGATO_HOME=env["LEGATO_HOME"],LEGATO_RUNTIME=str(launcher))
    case = (here.parent/"mac-hub.tsx.in").read_text()
    shots = os.getenv("LEGATO_TEST_SHOTS","")
    case=case.replace("AGENTA",a).replace("SKILLPATH",json.dumps(str(skill))).replace("SHOTS",json.dumps(shots))
    temp=root/("Fixture-"+uuid.uuid4().hex[:10]+".test.tsx")
    try:
        temp.write_text(case)
        sp.run(["nsh","-v","test","--target","macos",temp.name],cwd=root,env=app,check=True)
        t=cli("show",1)["turns"][0]
        assert t["harness"]==a and t["state"]=="done",t
        assert "skillOK" in cli("show",1)["messages"][-1]["body"]
        print("Desktop settings, assignment and routing OK")
    finally:
        temp.unlink(missing_ok=True)
        cli("stop")


if __name__=="__main__":
    if "--pi" in sys.argv:
        pi_agent()
    elif "--agent" in sys.argv:
        agent()
    else:
        with tempfile.TemporaryDirectory() as d:
            run(Path(d).resolve(),str(Path(sys.argv[1]).resolve()))
