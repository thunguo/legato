//! Optional, paid inference test. Only synthetic title inputs leave the test daemon.
use std::process::Stdio;
use std::time::Instant;

use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout, Command};

use super::{
    TestResult, TitleSource, clean_output, new_chat, setup_with_model, snapshot, start, wait_tasks,
};

/// Run with `LEGATO_TEST_CODEX_MODEL=<model> cargo test -p legato-daemon --lib live_codex_thread_title -- --ignored --nocapture`.
/// The loopback adapter translates Gateway requests for the signed-in CLI.
#[tokio::test]
#[ignore = "uses a logged-in Codex CLI and consumes real model quota"]
async fn live_codex_thread_title() -> TestResult {
    let model = std::env::var("LEGATO_TEST_CODEX_MODEL")?;
    let dir = tempdir()?;
    let (handle, client, ws, upstream) = setup_with_model(dir.path(), &model).await?;
    let work = tempdir()?;
    let mut child = Command::new("codex")
        .args([
            "app-server",
            "--stdio",
            "-c",
            "mcp_servers={}",
            "-c",
            "plugins={}",
        ])
        .current_dir(work.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut codex = Codex {
        stdin: child.stdin.take().ok_or("missing Codex stdin")?,
        lines: BufReader::new(child.stdout.take().ok_or("missing Codex stdout")?).lines(),
        id: 0,
    };
    codex
        .request(
            "initialize",
            json!({
                "clientInfo": {"name":"legato","version":env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi":true}
            }),
        )
        .await?;
    codex
        .send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}))
        .await?;

    for (draft, topic) in [
        (
            "请帮我排查用户登录后页面一直白屏的问题，给出具体排查步骤。",
            "白屏",
        ),
        ("你好", "问候"),
        (
            "Can you help me debug a Redis connection timeout in our Node.js worker?",
            "Redis",
        ),
    ] {
        let chat = new_chat(&client, &ws, draft).await?;
        start(&client, &chat.id, draft, "single").await?;
        let call = upstream.next().await?;
        let messages = &call.body["messages"];
        assert_eq!(call.body["model"], model);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["content"], draft);
        let started = Instant::now();
        let raw = codex.title(&model, messages).await?;
        eprintln!("Codex {model} ({:?}): {raw}", started.elapsed());
        call.text(&raw).await?;
        wait_tasks(&handle).await?;
        let saved = snapshot(&client, &chat.id).await?.thread;
        assert_eq!(saved.title_source, TitleSource::Generated);
        assert_eq!(Some(&saved.title), clean_output(&raw).as_ref());
        assert!(
            saved.title.contains(topic),
            "unexpected title: {}",
            saved.title
        );
        assert_ne!(chat.title, saved.title);
    }
    drop(codex);
    child.kill().await?;
    handle.shutdown().await;
    Ok(())
}

// Keep a single app-server alive, with a fresh ephemeral thread per request.
// The production SmallModel deadline still covers inference and the HTTP reply.
struct Codex {
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
    id: u32,
}

impl Codex {
    async fn send(&mut self, message: Value) -> TestResult {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await?;
        Ok(())
    }

    async fn read(&mut self) -> TestResult<Value> {
        let line = tokio::time::timeout(std::time::Duration::from_secs(15), self.lines.next_line())
            .await??
            .ok_or("Codex closed its output")?;
        let frame: Value = serde_json::from_str(&line)?;
        if let Some(error) = frame.get("error") {
            return Err(format!("Codex RPC failed: {error}").into());
        }
        Ok(frame)
    }

    async fn request(&mut self, method: &str, params: Value) -> TestResult<Value> {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}))
            .await?;
        loop {
            let frame = self.read().await?;
            if frame["id"] == self.id {
                return Ok(frame["result"].clone());
            }
        }
    }

    async fn title(&mut self, model: &str, messages: &Value) -> TestResult<String> {
        let thread = self
            .request(
                "thread/start",
                json!({
                    "model": model, "allowProviderModelFallback": false,
                    "baseInstructions": messages[0]["content"],
                    "sandbox":"read-only", "approvalPolicy":"never", "ephemeral":true,
                }),
            )
            .await?;
        assert_eq!(thread["model"], model);
        let id = thread["thread"]["id"]
            .as_str()
            .ok_or("missing Codex thread")?;
        self.request(
            "turn/start",
            json!({
                "threadId":id, "effort":"low",
                "input":[{"type":"text","text":messages[1]["content"]}]
            }),
        )
        .await?;
        let mut text = None;
        loop {
            let frame = self.read().await?;
            let params = &frame["params"];
            if params["threadId"] != id {
                continue;
            }
            match frame["method"].as_str() {
                Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                    text = params["item"]["text"].as_str().map(str::to_owned);
                }
                Some("turn/completed") => {
                    assert_eq!(params["turn"]["status"], "completed");
                    return text.ok_or_else(|| "Codex returned no title".into());
                }
                _ => {}
            }
        }
    }
}
