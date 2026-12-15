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
                    .find(|q| q["turn"] == id)
                {
                    let request = q["id"].as_i64().unwrap();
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
    ensure!(matches!(target, "codex" | "claude"), "选择 codex 或 claude");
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
