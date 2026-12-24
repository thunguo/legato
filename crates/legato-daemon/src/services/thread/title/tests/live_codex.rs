//! Optional, paid inference test. Only synthetic inputs leave the test daemon.
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};
use tempfile::tempdir;

use crate::infra::small_model::TestCodex as Client;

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
    let mut codex = Client::launch(Path::new("codex")).await?;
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
        let raw = generate(&mut codex, &model, messages).await?;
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
    handle.shutdown().await;
    Ok(())
}

// The Gateway fixtures reuse the same ephemeral transport as native SmallModel calls.
async fn generate(codex: &mut Client, model: &str, messages: &Value) -> TestResult<String> {
    let instruction = messages[0]["content"]
        .as_str()
        .ok_or("missing instructions")?;
    let input = messages[1]["content"].as_str().ok_or("missing input")?;
    let output = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let id = codex.start(Some(model), instruction).await?;
        codex.turn(&id, input).await
    })
    .await??;
    Ok(output)
}

/// Real model, production cooldown/worker/Gateway/JSON decoding and guarded DB writes.
/// The synthetic run avoids exposing any project, attachments or real user messages.
#[tokio::test]
#[ignore = "uses a logged-in Codex CLI and consumes real model quota"]
async fn live_codex_stage_summary() -> TestResult {
    use legato_protocol::{PushEvent, RunDeltaEvent, RunShape, RunStatus, ThreadPreviewListResult};
    let model = std::env::var("LEGATO_TEST_CODEX_MODEL")?;
    let dir = tempdir()?;
    std::fs::write(
        dir.path().join("stage-summary.json"),
        r#"{"stage_summary_cooldown_secs":1}"#,
    )?;
    let (handle, client, ws, upstream) = setup_with_model(dir.path(), &model).await?;
    let mut codex = Client::launch(Path::new("codex")).await?;
    let db = &handle.state.store;
    let input = "排查并修复登录白屏问题";
    let chat = new_chat(&client, &ws, "测试").await?;
    let run = db.create_run(
        &chat.id,
        RunShape::Single,
        Default::default(),
        "NEVER_FORWARD",
        Some("codex"),
        None,
    )?;
    db.set_thread_active_run(&chat.id, Some(&run.id))?;
    db.append_run_prompt(&chat.id, &run.id, "NEVER_FORWARD", Some(input))?;
    db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    client
        .raw_call("thread.preview.watch", json!({"enabled":true}))
        .await?;
    for i in 0..3 {
        if i == 1 {
            handle
                .state
                .publisher
                .emit(PushEvent::RunDelta(RunDeltaEvent {
                    run_id: run.id.clone(),
                    thread_id: chat.id.clone(),
                    node_id: "synthetic".into(),
                    agent_id: None,
                    chunk: "白屏修复完成，现在开始运行登录回归测试，验证修复效果。".into(),
                    done: false,
                }));
        } else if i == 2 {
            let end = db.update_run_status(
                &run.id,
                RunStatus::Succeeded,
                Some("登录白屏已修复，所有回归测试通过。"),
                None,
                None,
            )?;
            db.set_thread_active_run(&chat.id, None)?;
            handle.state.publisher.emit(PushEvent::RunUpdated(end));
        }
        let call = upstream.next().await?;
        assert_eq!(call.body["model"], model);
        assert!(!call.body.to_string().contains("NEVER_FORWARD"));
        let started = Instant::now();
        let raw = generate(&mut codex, &model, &call.body["messages"]).await?;
        eprintln!("Stage {i}, Codex {model} ({:?}): {raw}", started.elapsed());
        let json: Value = serde_json::from_str(&raw)?;
        let summary = json["summary"].as_str().ok_or("missing summary")?;
        assert!(json["changed"] == true && !summary.is_empty() && summary.chars().count() <= 20);
        call.text(&raw).await?;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let list: ThreadPreviewListResult = client
                    .call("thread.preview.list", &json!({"thread_ids":[chat.id]}))
                    .await?;
                if list.previews[0].stage_summary.as_deref() == Some(summary) {
                    return Ok::<_, legato_protocol::RpcError>(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
        })
        .await??;
    }
    drop(codex);
    handle.shutdown().await;
    Ok(())
}

/// No loopback provider or injected model. Exercise the same empty-vault path as the desktop.
#[tokio::test]
#[ignore = "uses a logged-in Codex CLI and consumes real model quota"]
async fn live_codex_without_gateway() -> TestResult {
    use crate::{DaemonConfig, start_server};
    use legato_client::DaemonClient;
    use legato_protocol::Workspace;
    use std::time::Duration;
    let dir = tempdir()?;
    let home = dir.path();
    let handle = start_server(DaemonConfig {
        home_dir: home.to_owned(),
        socket_path: home.join("test.sock"),
        db_path: home.join("test.db"),
        ws_port: None,
        allow_mock_fallback: false,
        live_cli_execution: true,
        mock_chunk_delay: Duration::ZERO,
    })
    .await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    assert!(handle.state.gateway.vault.has_no_providers());
    let project = home.join("workspace");
    std::fs::create_dir_all(&project)?;
    let ws: Workspace = client
        .call(
            "workspace.create",
            &json!({"name":"titles","root_path":project}),
        )
        .await?;
    let draft = "请帮我排查一下用户登录后页面白屏的问题，给出排查和修复建议。";
    let chat = new_chat(&client, &ws, draft).await?;
    let started = Instant::now();
    // The foreground agent is deliberately not Codex. Only the background
    // SmallModel uses the real signed-in CLI, with no HTTP adapter.
    let mut events = client.subscribe();
    client
        .raw_call(
            "run.start",
            json!({
                "thread_id":chat.id, "shape":"single", "agents":[{"agent_id":"legato-demo"}],
                "prompt":draft, "title_input":draft, "isolation_mode":"read_only"
            }),
        )
        .await?;
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let legato_protocol::PushEvent::ThreadUpdated(thread) = events.recv().await?.1
                && thread.id == chat.id
                && thread.title_source == TitleSource::Generated
            {
                return Ok::<_, tokio::sync::broadcast::error::RecvError>(());
            }
        }
    })
    .await??;
    let saved = snapshot(&client, &chat.id).await?;
    eprintln!(
        "Native title ({:?}) {}",
        started.elapsed(),
        saved.thread.title
    );
    assert_eq!(saved.thread.title_source, TitleSource::Generated);
    assert_ne!(saved.thread.title, chat.title);
    assert!(saved.thread.title.contains("白屏"));
    assert_eq!(saved.runs.len(), 1);
    assert_eq!(
        saved.runs[0].primary_agent_id.as_deref(),
        Some("legato-demo")
    );
    let started = Instant::now();
    let stage: Value = handle.state.small_model.generate_json(
        r#"Summarize this progress in Chinese as {"summary":"..."} in at most 15 Chinese characters. Include the term Redis."#,
        "已修复 Redis 连接超时，正在运行回归测试。"
    ).await?;
    eprintln!("Native JSON ({:?}) {stage}", started.elapsed());
    assert!(
        stage["summary"]
            .as_str()
            .is_some_and(|s| s.contains("Redis"))
    );
    assert!(handle.state.gateway.vault.has_no_providers());
    handle.shutdown().await;
    Ok(())
}
