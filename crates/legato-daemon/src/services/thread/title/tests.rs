mod live_codex;

use std::path::Path;
use std::time::Duration;

use legato_client::DaemonClient;
use legato_protocol::{
    ErrorCode, PushEvent, RunStartResult, RunStatus, Thread, ThreadSnapshot, TitleSource, Workspace,
};
use serde_json::json;
use tempfile::tempdir;
use tokio::time::timeout;

use super::{clean_input, clean_output, config, placeholder};
use crate::DaemonHandle;
use crate::infra::small_model::test_support::{TestResult, Upstream, daemon, provider};

const WAIT: Duration = Duration::from_secs(3);

async fn setup(home: &Path) -> TestResult<(DaemonHandle, DaemonClient, Workspace, Upstream)> {
    setup_with_model(home, "nano").await
}

async fn setup_with_model(
    home: &Path,
    model: &str,
) -> TestResult<(DaemonHandle, DaemonClient, Workspace, Upstream)> {
    let handle = daemon(home).await?;
    let upstream = Upstream::bind().await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("titles", &upstream.url()?, &[model]), None)?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let project = home.join("workspace");
    std::fs::create_dir_all(&project)?;
    let ws = client
        .call(
            "workspace.create",
            &json!({"name":"titles","root_path":project}),
        )
        .await?;
    Ok((handle, client, ws, upstream))
}

async fn new_chat(client: &DaemonClient, ws: &Workspace, title: &str) -> TestResult<Thread> {
    Ok(client
        .call(
            "thread.create",
            &json!({
                "workspace_id":ws.id,"title":title,"title_is_placeholder":true
            }),
        )
        .await?)
}

async fn start(
    client: &DaemonClient,
    id: &str,
    draft: &str,
    shape: &str,
) -> TestResult<RunStartResult> {
    let mut agents = vec![json!({"agent_id":"claude"})];
    if shape != "single" {
        agents.push(json!({"agent_id":"codex"}));
    }
    Ok(timeout(WAIT, client.call("run.start", &json!({
        "thread_id":id, "shape":shape, "agents":agents,
        "prompt":format!("{draft}\n\n[Legato 附件 · note.txt]\nATTACHMENT_BODY"),
        "title_input":draft, "references":[{"kind":"file","id":"private.txt","label":"PRIVATE_REFERENCE"}],
        "isolation_mode":"read_only"
    }))).await??)
}

async fn snapshot(client: &DaemonClient, id: &str) -> TestResult<ThreadSnapshot> {
    Ok(client.call("thread.get", &json!({"thread_id":id})).await?)
}

async fn wait_tasks(handle: &DaemonHandle) -> TestResult {
    timeout(WAIT, handle.state.run_service.wait_for_titles()).await??;
    timeout(WAIT, async {
        while handle.state.run_engine.active_run_count().await != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    Ok(())
}

#[test]
fn clean_single_line_names_and_keep_short_greetings() {
    assert_eq!(
        clean_output("  标题：“登录失败排查。”  ").as_deref(),
        Some("登录失败排查")
    );
    assert_eq!(
        clean_output("**SQLite Query Tuning**").as_deref(),
        Some("SQLite Query Tuning")
    );
    assert_eq!(clean_output("你好").as_deref(), Some("你好"));
    for bad in [
        "",
        "  ",
        "...",
        "标题：",
        "title\nexplanation",
        "```json",
        "<html>",
        "{\"title\":1}",
        "token=secret",
        "sk-proj-123456789012345",
    ] {
        assert!(clean_output(bad).is_none(), "{bad:?}");
    }
    assert!(clean_output(&"字".repeat(config::MAX_TITLE_CHARS + 1)).is_none());
    assert_eq!(placeholder(&"🦀".repeat(55)), "🦀".repeat(36));
    assert_eq!(clean_input("你好\n\n[引用 · foo]\nsecret"), "你好");
    assert_eq!(clean_input("你好\n\n[Legato 附件 · foo]\nsecret"), "你好");
}

#[tokio::test]
async fn chat_finishes_while_title_is_pending_and_live_update_survives_restart() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let chat = new_chat(&client, &ws, "你好").await?;
    let mut events = client.subscribe();
    let result = start(&client, &chat.id, "你好", "single").await?;
    let call = mock.next().await?;
    assert_eq!(call.body["messages"][1]["content"], "你好");
    // Withhold the model reply until the actual conversation has completed.
    timeout(WAIT, async {
        loop {
            if let PushEvent::RunUpdated(run) = events.recv().await?.1
                && run.id == result.run.id
                && run.status == RunStatus::Succeeded
            {
                return Ok::<_, tokio::sync::broadcast::error::RecvError>(());
            }
        }
    })
    .await??;
    let pending = snapshot(&client, &chat.id).await?;
    assert_eq!(pending.thread.title_source, TitleSource::Placeholder);
    assert!(pending.messages[0].content_md.contains("ATTACHMENT_BODY"));
    call.text("“日常问候。”").await?;
    let updated = timeout(WAIT, async {
        loop {
            if let (seq, PushEvent::ThreadUpdated(thread)) = events.recv().await?
                && thread.id == chat.id
                && thread.title_source == TitleSource::Generated
            {
                assert!(seq > 0);
                return Ok::<_, tokio::sync::broadcast::error::RecvError>(thread);
            }
        }
    })
    .await??;
    assert_eq!(updated.title, "日常问候");
    assert_eq!(snapshot(&client, &chat.id).await?.thread.title, "日常问候");
    wait_tasks(&handle).await?;
    handle.shutdown().await;

    let handle = daemon(dir.path()).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    assert_eq!(snapshot(&client, &chat.id).await?.thread.title, "日常问候");
    start(&client, &chat.id, "第二条消息", "single").await?;
    wait_tasks(&handle).await?;
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn manual_rename_wins_in_flight_even_with_identical_text() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let chat = new_chat(&client, &ws, "原名").await?;
    start(&client, &chat.id, "原名", "single").await?;
    let call = mock.next().await?;
    let mut events = client.subscribe();
    let manual: Thread = client
        .call(
            "thread.rename",
            &json!({"thread_id":chat.id,"title":" 原名 "}),
        )
        .await?;
    assert_eq!(manual.title_source, TitleSource::Manual);
    assert_eq!(manual.title, "原名");
    call.text("晚到的自动标题").await?;
    wait_tasks(&handle).await?;
    let mut seen_manual = false;
    while let Ok((_, event)) = events.try_recv() {
        if let PushEvent::ThreadUpdated(t) = event {
            assert_ne!(t.title_source, TitleSource::Generated);
            seen_manual |= t.title_source == TitleSource::Manual;
        }
    }
    assert!(seen_manual);
    let bad = client
        .raw_call("thread.rename", json!({"thread_id":chat.id,"title":"  "}))
        .await;
    assert!(bad.is_err_and(|e| e.code == ErrorCode::InvalidParams));
    let missing = client
        .raw_call(
            "thread.rename",
            json!({"thread_id":"missing","title":"新名称"}),
        )
        .await;
    assert!(missing.is_err_and(|e| e.code == ErrorCode::NotFound));
    client
        .raw_call(
            "thread.rename",
            json!({"thread_id":chat.id,"title":"手工命名"}),
        )
        .await?;
    handle.shutdown().await;
    let handle = daemon(dir.path()).await?;
    let saved = handle.state.store.get_thread(&chat.id)?;
    assert_eq!(saved.title_source, TitleSource::Manual);
    assert_eq!(saved.title, "手工命名");
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn shared_model_gets_bounded_redacted_draft_once_per_compare_or_discussion() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    for shape in ["compare", "discuss"] {
        let draft = format!(
            "Review Bearer topsecret\nAPI_KEY=secret42\n{}",
            "字".repeat(1200)
        );
        let chat = new_chat(&client, &ws, &draft).await?;
        assert_eq!(chat.title.chars().count(), 36);
        assert!(!chat.title.contains("topsecret"));
        let run = start(&client, &chat.id, &draft, shape).await?;
        assert!(run.nodes.len() >= 2);
        let call = mock.next().await?;
        let text = call.body["messages"][1]["content"]
            .as_str()
            .ok_or("missing title input")?;
        assert_eq!(text.chars().count(), 1000);
        assert!(text.contains("[REDACTED]"));
        for forbidden in [
            "topsecret",
            "secret42",
            "ATTACHMENT_BODY",
            "PRIVATE_REFERENCE",
            "note.txt",
        ] {
            assert!(!call.body.to_string().contains(forbidden));
        }
        call.text("多模型协作分析").await?;
        wait_tasks(&handle).await?;
        assert_eq!(
            snapshot(&client, &chat.id).await?.thread.title,
            "多模型协作分析"
        );
    }
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn two_parallel_first_sends_issue_one_title_job_with_gateway_fallback() -> TestResult {
    let dir = tempdir()?;
    let (handle, first, ws, mock) = setup(dir.path()).await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("titles", &mock.url()?, &["mini", "nano"]), None)?;
    let second = DaemonClient::connect(&handle.socket_path).await?;
    let chat = new_chat(&first, &ws, "Draft").await?;
    let (r1, r2) = tokio::join!(
        start(&first, &chat.id, "First candidate", "single"),
        start(&second, &chat.id, "Second candidate", "single"),
    );
    // Phase 2 CAS (`NoDualActiveRun`): under concurrent sends on the same thread, at least one
    // wins ownership and any colliding send while busy cleanly receives `Conflict`.
    assert!(
        r1.is_ok() || r2.is_ok(),
        "at least one concurrent start must win ownership: r1={r1:?}, r2={r2:?}"
    );
    for err in [r1.err(), r2.err()].into_iter().flatten() {
        assert!(
            err.to_string().contains("already has active run")
                || err.to_string().contains("Conflict"),
            "unexpected non-conflict error under concurrent start: {err}"
        );
    }
    let original = mock.next().await?;
    let input = original.body["messages"][1]["content"].clone();
    let first_msg = handle
        .state
        .store
        .list_messages(&chat.id)?
        .into_iter()
        .find(|msg| msg.role == legato_protocol::MessageRole::User)
        .ok_or("missing first prompt")?;
    assert_eq!(
        Some(first_msg.content_md.lines().next().ok_or("missing draft")?),
        input.as_str()
    );
    assert_eq!(original.body["model"], "nano");
    original
        .respond(404, json!({"error":{"code":"model_not_found"}}))
        .await?;
    let backup = mock.next().await?;
    assert_eq!(backup.body["model"], "mini");
    assert_eq!(backup.body["messages"][1]["content"], input);
    backup.text("Concurrent requests").await?;
    wait_tasks(&handle).await?;
    assert_eq!(
        snapshot(&first, &chat.id).await?.thread.title,
        "Concurrent requests"
    );
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn no_model_and_malformed_title_preserve_placeholder_without_retry() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let chat = new_chat(&client, &ws, "Original").await?;
    start(&client, &chat.id, "Original", "single").await?;
    mock.next()
        .await?
        .text("A title\nAn unexpected explanation")
        .await?;
    wait_tasks(&handle).await?;
    start(&client, &chat.id, "Try again", "single").await?;
    wait_tasks(&handle).await?;
    let pending = snapshot(&client, &chat.id).await?.thread;
    assert_eq!(pending.title, "Original");
    assert_eq!(pending.title_source, TitleSource::Placeholder);

    handle.state.gateway.vault.delete_provider("titles")?;
    let chat = new_chat(&client, &ws, "Unavailable").await?;
    start(&client, &chat.id, "Unavailable", "single").await?;
    wait_tasks(&handle).await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("titles", &mock.url()?, &["nano"]), None)?;
    start(&client, &chat.id, "Provider now online", "single").await?;
    wait_tasks(&handle).await?;
    assert_eq!(
        snapshot(&client, &chat.id).await?.thread.title,
        "Unavailable"
    );
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn explicit_names_and_missing_drafts_never_send_inference_requests() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let fixed: Thread = client
        .call(
            "thread.create",
            &json!({"workspace_id":ws.id,"title":"终端错误排查"}),
        )
        .await?;
    assert_eq!(fixed.title_source, TitleSource::Manual);
    start(&client, &fixed.id, "run command", "single").await?;
    let chat = new_chat(&client, &ws, "Untitled").await?;
    client
        .raw_call(
            "run.start",
            json!({
                "thread_id":chat.id, "prompt":"PRIVATE_ATTACHMENT", "shape":"single",
                "agents":[{"agent_id":"claude"}]
            }),
        )
        .await?;
    let named = new_chat(&client, &ws, "Untitled").await?;
    client
        .raw_call(
            "thread.rename",
            json!({"thread_id":named.id,"title":"My title"}),
        )
        .await?;
    start(&client, &named.id, "Unsent draft", "single").await?;
    wait_tasks(&handle).await?;
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    assert_eq!(snapshot(&client, &named.id).await?.thread.title, "My title");
    assert_eq!(
        snapshot(&client, &fixed.id).await?.thread.title,
        "终端错误排查"
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn workflow_on_a_new_chat_never_uses_the_title_model() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let chat = new_chat(&client, &ws, "Workflow").await?;
    client
        .raw_call(
            "run.start",
            json!({
                "thread_id": chat.id, "prompt": "Run workflow", "shape": "dag",
                "title_input": "Do not send this to the title model",
                "isolation_mode": "read_only",
                "workflow_yaml": "name: Test\nnodes:\n  - id: prep\n    kind: agent\n    agent: claude\n    prompt: Prepare"
            }),
        )
        .await?;
    wait_tasks(&handle).await?;
    assert_eq!(snapshot(&client, &chat.id).await?.thread.title, "Workflow");
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn shutdown_cancels_inference_without_requeueing_on_restart() -> TestResult {
    let dir = tempdir()?;
    let (handle, client, ws, mock) = setup(dir.path()).await?;
    let chat = new_chat(&client, &ws, "Keep me").await?;
    start(&client, &chat.id, "Keep me", "single").await?;
    let _held = mock.next().await?;
    timeout(WAIT, async {
        while handle.state.run_engine.active_run_count().await > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?;
    timeout(WAIT, handle.shutdown()).await?;
    let handle = daemon(dir.path()).await?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    start(&client, &chat.id, "Next message", "single").await?;
    wait_tasks(&handle).await?;
    let saved = snapshot(&client, &chat.id).await?.thread;
    assert_eq!(saved.title, "Keep me");
    assert_eq!(saved.title_source, TitleSource::Placeholder);
    assert!(
        timeout(Duration::from_millis(40), mock.0.accept())
            .await
            .is_err()
    );
    handle.shutdown().await;
    Ok(())
}
