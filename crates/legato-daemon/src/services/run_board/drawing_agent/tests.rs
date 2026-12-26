use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn prompt_examples_form_a_valid_sequence() -> TestResult {
    let mut scene = None;
    for part in include_str!("../drawing_prompt.md")
        .split("```json")
        .skip(1)
    {
        let (example, _) = part.split_once("```").ok_or("unclosed example")?;
        for patch in stream::Stream::default().push(example.trim_start_matches('l'), true) {
            scene = Some(super::super::scene::merge(scene.as_ref(), patch?)?);
        }
    }
    assert!(scene.is_some());
    Ok(())
}

#[test]
fn disable_each_configured_mcp_server_without_copying_settings() -> TestResult {
    let reply = json!({"config":{
        "model":"custom", "mcp_servers":{
            "one":{"url":"private","enabled":true},
            "two":{"command":"private"}
        }
    }});
    assert_eq!(
        isolated_config(reply)?,
        json!({"mcp_servers":{
            "one":{"enabled":false},"two":{"enabled":false}
        }})
    );
    assert!(isolated_config(json!({"config":{}})).is_err());
    Ok(())
}

#[test]
fn accept_only_own_turn_and_own_tools() {
    let mut frame = json!({"method":"item/tool/call","params":{"threadId":"draw","turnId":"1","tool":"legato_board_update"}});
    assert!(!is_tool_call(&frame, "draw", "1"));
    frame["params"]["tool"] = json!(DETAIL);
    assert!(!is_tool_call(&frame, "work", "1"));
    assert!(!is_tool_call(&frame, "draw", "2"));
    assert!(is_tool_call(&frame, "draw", "1"));
    frame["params"]["namespace"] = json!("mcp");
    assert!(!is_tool_call(&frame, "draw", "1"));
    frame["params"]["namespace"] = Value::Null;
    frame["params"]["tool"] = json!("exec_command");
    assert!(!is_tool_call(&frame, "draw", "1"));
}

#[test]
fn answer_in_requested_tool_result_format() {
    let format = json!({"supportedResultFormat":"structuredContent"});
    let detail = json!({"text":"42 GiB"});
    assert_eq!(
        tool_response(&format, Ok(detail.clone())),
        json!({"success":true,"structuredContent":detail})
    );
    assert_eq!(
        tool_response(&format, Err("stale".into())),
        json!({"success":false,"errorMessage":"stale"})
    );
    let reply = tool_response(&Value::Null, Ok(detail.clone()));
    assert_eq!(reply["contentItems"][0]["text"], detail.to_string());
    assert_eq!(
        tool_response(&Value::Null, Err("stale".into()))["success"],
        false
    );
}

#[cfg(unix)]
#[tokio::test]
async fn reuses_isolated_thread_without_forwarding_text_or_approvals() -> TestResult {
    use super::super::Command::{Detail, Draw};
    use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
    let temp = tempfile::tempdir()?;
    let mock = temp.path().join("mock.py");
    fs::write(
        &mock,
        r#"#!/usr/bin/env python3
import json, sys
def read():
    return json.loads(input())
def send(**msg):
    print(json.dumps(msg), flush=True)
def tool(i, name, args):
    send(id=i,method="item/tool/call",params={"threadId":"draw","turnId":turn,"tool":name,
        "arguments":args,"supportedResultFormat":"structuredContent"})
    response = read()
    assert response["id"] == i
    return response["result"]
assert "shell_tool" in sys.argv and "hooks" in sys.argv
assert read()["method"] == "initialize"
send(id=1, result={})
assert read()["method"] == "initialized"
req = read()
assert req["method"] == "config/read"
send(id=req["id"], result={"config":{"mcp_servers":{"custom":{"command":"anything"}}}})
req = read()
p = req["params"]
assert req["method"] == "thread/start" and p["ephemeral"]
assert sorted(t["name"] for t in p["dynamicTools"]) == ["get_tool_detail"]
assert p["config"]["mcp_servers"]["custom"] == {"enabled":False}
assert p["approvalPolicy"] == "never" and p["sandbox"] == "read-only"
send(id=req["id"], result={"thread":{"id":"draw","ephemeral":True},"model":"selected",
    "modelProvider":"openai","approvalPolicy":"never","sandbox":{"type":"readOnly","networkAccess":False}})
for turn in ["first","second"]:
    req = read()
    p = req["params"]
    assert req["method"] == "turn/start" and p["threadId"] == "draw" and p["effort"] == "medium"
    assert p["input"][0]["text"] == turn
    send(id=req["id"],result={"turn":{"id":turn}})
    send(method="turn/completed",params={"threadId":"draw","turn":{"id":"old","status":"failed"}})
    send(method="item/agentMessage/delta",params={"threadId":"draw","delta":"untrusted"})
    send(id=99,method="item/commandExecution/requestApproval",params={"threadId":"draw","turnId":turn})
    denied = read()
    assert denied["id"] == 99 and denied["error"]["code"] == -32601
    if turn == "first":
        start = json.dumps({"layout":"space","components":{"space":{"type":"metric",
            "data":{"label":"free","value":42,"unit":"GiB"}}}})
        second = json.dumps({"components":{"space":{"data":{"value":41}}}})
        def delta(part):
            send(method="item/agentMessage/delta",params={"threadId":"draw","turnId":turn,"itemId":"msg","delta":part})
        def complete(item, text):
            send(method="item/completed",params={"threadId":"draw","turnId":turn,
                "item":{"type":"agentMessage","id":item,"text":text}})
        send(method="item/agentMessage/delta",params={"threadId":"draw","turnId":"old","itemId":"msg","delta":start})
        delta(start[:16])
        delta(start[16:])
        # Do not send the rest until the test confirms the first object arrived.
        detail = tool(101, "get_tool_detail", {"call_id":"disk"})
        assert detail["structuredContent"] == {"text":"42 GiB"}
        delta("\n"+second[:16])
        complete("msg",start+"\n"+second)
        complete("msg",start+"\n"+second)
        delta(start)
        complete("fallback",json.dumps({"components":{"space":{"data":{"value":40}}}}))
    send(method="turn/completed",params={"threadId":"draw","turn":{"id":turn,"status":"completed"}})
"#,
    )?;
    fs::set_permissions(&mock, fs::Permissions::from_mode(0o700))?;
    let mut options = DrawingOptions {
        model: Some("selected".into()),
        reasoning_effort: Some("medium".into()),
        binding: None,
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::time::timeout(Duration::from_secs(5), async {
        let job = tokio::spawn(async move {
            let mut agent = DrawingAgent::launch(&mock, &options, None).await?;
            agent.turn(&tx, "r", "first").await?;
            agent.turn(&tx, "r", "second").await?;
            let dir = agent._work.path().to_owned();
            drop(agent);
            assert!(!dir.exists());
            options.model = Some("unavailable".into());
            assert!(
                matches!(DrawingAgent::launch(&mock, &options, None).await,Err(e) if e==UNAVAILABLE)
            );
            Ok::<(), String>(())
        });
        let mut scene = None;
        let mut updates = Vec::new();
        while let Some(cmd) = rx.recv().await {
            match cmd {
                Detail {
                    run,
                    task,
                    call,
                    reply,
                } => {
                    assert_eq!(task, job.id());
                    assert_eq!(run, "r");
                    assert_eq!(call, "disk");
                    assert_eq!(updates, [json!(42)]);
                    reply
                        .send(Ok(json!({"text":"42 GiB"})))
                        .map_err(|_| "detail request dropped")?;
                }
                Draw {
                    run,
                    task,
                    patch,
                    reply,
                } => {
                    assert_eq!(task, job.id());
                    assert_eq!(run, "r");
                    let merged = super::super::scene::merge(scene.as_ref(), patch?);
                    reply
                        .send(merged.map(|next| {
                            updates.push(next["components"]["space"]["data"]["value"].clone());
                            scene = Some(next);
                            1
                        }))
                        .map_err(|_| "drawing request dropped")?;
                }
                _ => return Err("unexpected command".into()),
            }
        }
        job.await??;
        assert_eq!(updates, [json!(42), json!(41), json!(40)]);
        assert_eq!(
            scene.ok_or("missing drawing")?["components"]["space"]["data"]["value"],
            40
        );
        Ok(())
    })
    .await?
}
