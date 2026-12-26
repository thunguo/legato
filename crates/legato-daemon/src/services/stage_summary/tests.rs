use super::*;
use crate::infra::small_model::test_support::{TestResult, Upstream, daemon, provider};
use legato_client::DaemonClient;
use legato_protocol::{RunShape, ThreadPreviewListResult};
use serde_json::json;
use tempfile::tempdir;
use tokio::time::timeout;

#[test]
fn configured_cooldown_has_safe_default() -> TestResult {
    let dir = tempdir()?;
    assert_eq!(cooldown(dir.path()).as_secs(), 15);
    let path = dir.path().join("stage-summary.json");
    for (value, expected) in [(0, 15), (3, 3), (9_999_999, 15)] {
        std::fs::write(
            &path,
            json!({"stage_summary_cooldown_secs":value}).to_string(),
        )?;
        assert_eq!(cooldown(dir.path()).as_secs(), expected);
    }
    Ok(())
}

#[test]
fn sanitizes_and_bounds_model_context_and_rejects_invalid_answers() -> TestResult {
    assert_eq!(clean("继续\n\n[Legato 附件 · a]\nsecret", 100), "继续");
    assert!(!clean("API_KEY=secret\nsome text", 100).contains("secret"));
    assert!(
        label(Answer {
            changed: false,
            summary: Some("不要覆盖".into())
        })
        .is_none()
    );
    for bad in [
        "\n",
        "a\nb",
        "/private/path",
        "API_KEY=secret",
        "123456789012345678901",
    ] {
        assert!(
            label(Answer {
                changed: true,
                summary: Some(bad.into())
            })
            .is_none()
        );
    }
    let mut event: RunActivityEvent = serde_json::from_value(json!({
        "id":"1","run_id":"r","thread_id":"t","node_id":"n","kind":"tool_started",
        "label":"shell","detail":"PRIVATE_OUTPUT","command":"cargo test --token PRIVATE_KEY",
        "path":"/PRIVATE_DIR/src/login.rs","created_at":10
    }))?;
    let action = activity(&event).ok_or("missing action")?;
    assert!(action.contains("login.rs") && action.contains("cargo") && !action.contains("PRIVATE"));
    for ignored in [
        RunActivityKind::ThinkingDelta,
        RunActivityKind::ToolOutputDelta,
    ] {
        event.kind = ignored;
        assert!(activity(&event).is_none());
    }
    Ok(())
}

#[tokio::test]
async fn watch_is_idempotent_and_released_on_disconnect() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let first = DaemonClient::connect(&handle.socket_path).await?;
    let second = DaemonClient::connect(&handle.socket_path).await?;
    let mut count = handle.state.preview_demand.subscribe();
    for c in [&first, &first, &second] {
        c.raw_call("thread.preview.watch", json!({"enabled":true}))
            .await?;
    }
    assert_eq!(*count.borrow(), 2);
    for _ in 0..2 {
        first
            .raw_call("thread.preview.watch", json!({"enabled":false}))
            .await?;
    }
    assert_eq!(*count.borrow(), 1);
    drop(second);
    timeout(Duration::from_secs(3), count.wait_for(|n| *n == 0)).await??;
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn preview_follows_effective_input_and_rejects_stale_writes() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let db = &handle.state.store;
    let ws = db.create_workspace("demo", "/tmp", Default::default(), Default::default())?;
    let thread = db.create_thread(&ws.id, None, "标题", ws.mode)?;
    let id = &thread.id;
    let ids = std::slice::from_ref(id);
    assert!(db.thread_previews(Some(ids))?.is_empty());
    let run = db.create_run(
        id,
        RunShape::Single,
        Default::default(),
        "full prompt",
        Some("claude"),
        None,
    )?;
    db.append_run_prompt(id, &run.id, "full prompt", Some("第一条"))?;
    db.set_thread_active_run(id, Some(&run.id))?;
    let active = db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    let queue = db.enqueue_composer_message(id, "第二条", Some("第二条"), &[], &[], false, None)?;
    assert_eq!(
        db.thread_previews(None)?[0].last_user_message.as_deref(),
        Some("第一条")
    );
    let edited = db.update_queued_thread_message(&queue.id, Some("稍后"), None)?;
    assert_eq!(edited.user_input.as_deref(), Some("稍后"));
    db.record_live_input(&run.id, "继续")?;
    let messages = db.list_messages(id)?;
    assert_eq!(messages[0].content_md, "full prompt");
    assert_eq!(messages[0].run_id, None);
    let updated = db.get_thread(id)?.updated_at;
    assert!(db.update_stage_summary(id, &run.id, active.run_epoch, "正在检查", false)?);
    assert_eq!(db.get_thread(id)?.updated_at, updated);
    assert!(!db.update_stage_summary(id, &run.id, active.run_epoch - 1, "旧阶段", false)?);
    let end = db.update_run_status(&run.id, RunStatus::Failed, None, Some("error"), None)?;
    db.set_thread_active_run(id, None)?;
    assert!(db.update_stage_summary(id, &run.id, end.run_epoch, "检查失败", true)?);
    assert!(!db.update_stage_summary(id, &run.id, active.run_epoch, "迟到", false)?);
    let row = &db.thread_previews(Some(ids))?[0];
    assert_eq!(row.last_user_message.as_deref(), Some("继续"));
    assert_eq!(row.stage_summary.as_deref(), Some("检查失败"));
    let next = db.create_run(id, RunShape::Single, Default::default(), "稍后", None, None)?;
    db.append_run_prompt(id, &next.id, "稍后", Some("稍后"))?;
    assert!(!db.update_stage_summary(id, &run.id, end.run_epoch, "上轮结果", true)?);
    assert!(db.thread_previews(Some(ids))?[0].stage_summary.is_none());
    assert!(db.thread_previews(None)?.is_empty());
    handle.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn coalesces_activity_without_polling_and_prioritizes_completion() -> TestResult {
    let dir = tempdir()?;
    let handle = daemon(dir.path()).await?;
    let db = &handle.state.store;
    let upstream = Upstream::bind().await?;
    handle
        .state
        .gateway
        .vault
        .upsert_provider(provider("stages", &upstream.url()?, &["nano"]), None)?;
    let client = DaemonClient::connect(&handle.socket_path).await?;
    let ws = db.create_workspace("demo", "/tmp", Default::default(), Default::default())?;
    let id = db.create_thread(&ws.id, None, "标题", ws.mode)?.id;
    let run = db.create_run(
        &id,
        RunShape::Single,
        Default::default(),
        "private",
        None,
        None,
    )?;
    db.append_run_prompt(&id, &run.id, "private", Some("修复登录"))?;
    db.set_thread_active_run(&id, Some(&run.id))?;
    let active = db.update_run_status(&run.id, RunStatus::Running, None, None, None)?;
    handle.state.publisher.emit(PushEvent::RunUpdated(active));
    let short = Duration::from_millis(120);
    assert!(timeout(short, upstream.next()).await.is_err());
    client
        .raw_call("thread.preview.watch", json!({"enabled":true}))
        .await?;
    let call = upstream.next().await?;
    assert!(!call.body.to_string().contains("private"));
    let node = db.create_run_node(
        &run.id,
        "main",
        legato_protocol::NodeKind::Agent,
        "检查登录",
        Some("codex"),
        None,
        &[],
        None,
    )?;
    for i in 0..12 {
        let event = serde_json::from_value(json!({
            "id":i.to_string(),"run_id":run.id,"thread_id":id,"node_id":node.id,
            "kind":"tool_started","agent_id":"codex","label":format!("测试 {i}"),"created_at":i
        }))?;
        handle.state.publisher.emit(PushEvent::RunActivity(event));
    }
    call.text(r#"{"changed":true,"summary":"正在修复登录"}"#)
        .await?;
    assert!(timeout(short, upstream.next()).await.is_err());
    let list: ThreadPreviewListResult = client
        .call("thread.preview.list", &json!({"thread_ids":[id]}))
        .await?;
    assert_eq!(list.previews[0].current_action.as_deref(), Some("测试 11"));
    let end = db.update_run_status(&run.id, RunStatus::Succeeded, Some("修复完成"), None, None)?;
    db.set_thread_active_run(&id, None)?;
    handle
        .state
        .publisher
        .emit(PushEvent::RunUpdated(end.clone()));
    let final_call = upstream.next().await?;
    let input: serde_json::Value = serde_json::from_str(
        final_call.body["messages"][1]["content"]
            .as_str()
            .ok_or("input")?,
    )?;
    assert_eq!(input["status"], "succeeded");
    assert_eq!(
        input["activities"].as_array().ok_or("no actions")?.len(),
        10
    );
    final_call
        .text(r#"{"changed":true,"summary":"登录修复完成"}"#)
        .await?;
    timeout(Duration::from_secs(3), async {
        while db.thread_previews(Some(std::slice::from_ref(&id)))?[0]
            .stage_summary
            .as_deref()
            != Some("登录修复完成")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, legato_db::DbError>(())
    })
    .await??;
    handle.state.publisher.emit(PushEvent::RunUpdated(end));
    assert!(timeout(short, upstream.next()).await.is_err());
    handle.shutdown().await;
    Ok(())
}
