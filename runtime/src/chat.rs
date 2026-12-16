//! A thin client for the same durable queue used by the individual CLI commands.
use crate::{db::Store, service};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    io::{self, Write},
    thread,
    time::Duration,
};
use uuid::Uuid;

fn line(label: &str) -> Result<Option<String>> {
    print!("{label}");
    io::stdout().flush()?;
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        return Ok(None);
    }
    Ok(Some(input.trim_end_matches(['\r', '\n']).into()))
}
fn print_history(view: &Value) {
    for m in view["messages"].as_array().unwrap() {
        let source = if m["role"] == "assistant" {
            m["harness"].as_str()
        } else {
            m["role"].as_str()
        };
        println!(
            "{} › {}",
            source.unwrap_or("?"),
            m["body"].as_str().unwrap_or("")
        );
    }
}
fn wait(store: &mut Store, session: i64, id: i64) -> Result<bool> {
    let mut after = 0;
    let mut printed = false;
    let mut announced = std::collections::HashSet::new();
    loop {
        let status = store
            .db
            .query_row("SELECT state,error FROM turns WHERE id=?", [id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
        loop {
            let events = store.events(id, after)?;
            let page = events.as_array().unwrap();
            for event in page {
                after = event["id"].as_i64().unwrap();
                if event["kind"] == "interaction" {
                    println!("\n· {}", event["data"]["label"].as_str().unwrap_or(""));
                }
                if event["kind"] == "delta" {
                    print!("{}", event["data"].as_str().unwrap_or(""));
                    io::stdout().flush()?;
                    printed = true;
                }
            }
            if page.len() < 200 {
                break;
            }
        }
        if matches!(status.0.as_str(), "running" | "waiting") {
            for q in store
                .inbox()?
                .as_array()
                .unwrap()
                .iter()
                .filter(|q| q["turn"] == id && q["fields"][0]["blocking"] == false)
            {
                let request = q["id"].as_i64().unwrap();
                if announced.insert(request) {
                    println!(
                        "\n可稍后回答 · {} · 在另一终端使用 answer {request} 提交",
                        q["fields"][0]["question"].as_str().unwrap_or("")
                    );
                }
            }
        }
        match status.0.as_str() {
            "done" => {
                let final_text: String = store.db.query_row(
                    "SELECT body FROM messages WHERE turn=? AND role='assistant'",
                    [id],
                    |r| r.get(0),
                )?;
                if !printed {
                    print!("{final_text}")
                }
                println!();
                return Ok(true);
            }
            "waiting" => {
                let questions = store.inbox()?;
                if let Some(q) = questions
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|q| q["turn"] == id && q["fields"][0]["blocking"] != false)
                {
                    let request = q["id"].as_i64().unwrap();
                    let f = &q["fields"][0];
                    if matches!(f["interaction"].as_str(), Some("confirmation" | "form")) {
                        println!(
                            "\n外部工具 · {}\n服务说明 · {}\n授权后可能读取界面并操作外部应用。",
                            f["source"].as_str().unwrap_or(""),
                            f["message"].as_str().unwrap_or("")
                        );
                        let Some(action) = line(
                            "允许本次请求、拒绝、取消请求（accept / decline / cancel，/exit 保留待办）› ",
                        )?
                        else {
                            return Ok(false);
                        };
                        if action == "/exit" {
                            return Ok(false);
                        }
                        let content = if action != "accept" {
                            Value::Null
                        } else if f["interaction"] == "confirmation" {
                            serde_json::json!({})
                        } else {
                            println!("填写非敏感字段 · {}", q["fields"]);
                            let Some(raw) = line("JSON 对象 › ")? else {
                                return Ok(false);
                            };
                            if raw == "/exit" {
                                return Ok(false);
                            }
                            let Ok(v) = serde_json::from_str(&raw) else {
                                eprintln!("内容必须是 JSON 对象");
                                continue;
                            };
                            v
                        };
                        let result = serde_json::json!({"action":action,"content":content});
                        if let Err(e) = store.answer(request, &result.to_string()) {
                            eprintln!("{e}")
                        }
                        continue;
                    }
                    let mut answer = serde_json::json!({});
                    for f in q["fields"].as_array().unwrap() {
                        println!("\n{}", f["question"].as_str().unwrap_or(""));
                        if let Some(preview) = f["patch"].as_str() {
                            println!("{}\n{}", f["cwd"].as_str().unwrap_or_default(), preview);
                        }
                        if let Some(options) = f["options"].as_array() {
                            for opt in options {
                                println!(
                                    "  · {}  {}",
                                    opt["label"].as_str().unwrap_or(""),
                                    opt["description"].as_str().unwrap_or("")
                                );
                            }
                        }
                        let Some(value) = line("答复（/exit 保留待办）› ")? else {
                            return Ok(false);
                        };
                        if value == "/exit" {
                            return Ok(false);
                        }
                        answer[f["id"].as_str().context("缺少字段 ID")?] = Value::String(value);
                    }
                    if let Err(e) = store.answer(request, &answer.to_string()) {
                        eprintln!("{e}")
                    }
                }
            }
            "running" | "queued" => {}
            state => {
                println!("\n任务 {id} · {state} {}", status.1.unwrap_or_default());
                return Ok(true);
            }
        }
        if service::status(store, false)?["worker"] != true {
            eprintln!("\n服务已离线，请在重启服务后查看会话 {session} 的任务 {id}。");
            return Ok(false);
        }
        thread::sleep(Duration::from_millis(160));
    }
}

pub fn chat(store: &mut Store, session: i64, mut target: &str) -> Result<()> {
    ensure!(legato_runtime::hub::valid(target), "请选择已注册的工具");
    let snap = store.show(session)?;
    println!(
        "Legato · {} · 会话 {session}",
        snap["title"].as_str().unwrap_or("")
    );
    print_history(&snap);
    println!("切换下一条消息  /codex  /claude  /plan（Codex 计划模式）  /history  /exit");
    println!("发送将调用所选本机工具，并在需要时转交本会话已完成的原文。");
    loop {
        let Some(text) = line(&format!("{target} › "))? else {
            break;
        };
        match text.trim() {
            "/exit" => break,
            "/codex" => target = "codex",
            "/claude" => target = "claude",
            "/plan" => target = "plan",
            "/history" => print_history(&store.show(session)?),
            "" => continue,
            _ => {
                let status = service::status(store, false)?;
                ensure!(
                    status["worker"] == true && status["draining"] == false,
                    "请先在另一个终端启动 serve"
                );
                let key = Uuid::new_v4().to_string();
                let h = if target == "plan" { "codex" } else { target };
                let sent = store.enqueue(session, h, &text, &key, false, target == "plan")?;
                let id = sent["turn"].as_i64().unwrap();
                println!("任务 {id} · {h}");
                if !wait(store, session, id)? {
                    break;
                }
            }
        }
    }
    Ok(())
}
