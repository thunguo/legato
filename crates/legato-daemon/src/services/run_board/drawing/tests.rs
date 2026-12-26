use super::super::tests::seed_with_mode;
use super::*;
use crate::infra::small_model::test_support::{TestResult, daemon};

fn assign(s: &mut Session, final_call: bool) -> TestResult<tokio::task::Id> {
    let task = tokio::spawn(std::future::pending::<()>());
    s.task = Some(task.abort_handle());
    let d = s.drawing.as_mut().ok_or("missing drawing")?;
    d.deadline = Some(Instant::now() + DRAW_TIMEOUT);
    d.final_call = final_call;
    d.submitted = false;
    Ok(task.id())
}

#[tokio::test]
async fn codex_scene_is_durable_without_watchers_and_rejected_writes_are_invisible() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let db = &h.state.store;
    let (_, id, node) = seed_with_mode(db, Some(true))?;
    let mut w = Worker {
        db: db.clone(),
        model: h.state.small_model.clone(),
        publisher: h.state.publisher.clone(),
        runtime: Runtime::new(
            h.state.board_tx.clone(),
            h.state.agents.clone(),
            h.state.gateway.clone(),
            dir.path(),
        ),
        sessions: HashMap::new(),
        sources: HashMap::new(),
        jobs: JoinSet::new(),
        draw_jobs: JoinSet::new(),
    };
    w.input(&id, BoardInput::Start).await;
    let epoch = db.get_run_node(&node)?.attempt_epoch;
    let s = w.sessions.get_mut(&id).ok_or("session")?;
    assert!(!s.visible());
    assert_eq!(s.ctx.goal, "演示二分查找的原理");
    let task = assign(s, false)?;
    let activity = BoardInput::Detail {
        node: node.clone(),
        attempt: epoch,
        call: "baseline".into(),
        text: "transient".into(),
    };
    w.input(&id, activity).await;
    assert_eq!(w.detail(&id, task, "baseline")?["result"], "transient");
    assert!(w.detail("other", task, "baseline").is_err());
    let initial = json!({"layout":"t","components":{"t":{"type":"metric","data":{"label":"Latency","unit":"ms","value":null}}}});
    let rev = w.draw(&id, task, initial).await?;
    assert!(
        !db.load_board(&id)?
            .ok_or("board")?
            .snapshot_json
            .contains("transient")
    );
    let owner = Uuid::new_v4();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let first = w
        .update_watch(
            owner,
            tx,
            RunBoardWatchParams {
                run_id: id.clone(),
                enabled: true,
            },
        )
        .await?
        .board
        .ok_or("initial")?;
    assert!(first.native_board && first.board_enabled && first.cards.is_empty());
    assert_eq!(first.revision, rev);
    for bad in [
        json!({"layout":"missing","components":{"t":{"data":{"value":800}}}}),
        json!({"components":{"t":{"type":"text","data":{"title":"Changed"}}}}),
        json!({"run_id":"other","layout":"t"}),
    ] {
        assert!(w.draw(&id, task, bad).await.is_err());
    }
    let mut stale = db.load_board(&id)?.ok_or("board")?;
    stale.revision += 1;
    for writer in [
        ("wrong", epoch, false),
        (&node, epoch + 1, false),
        (&node, epoch, true),
    ] {
        assert!(db.save_board_snapshot(&id, &stale, Some(writer)).is_err());
    }
    assert_eq!(db.load_board(&id)?.ok_or("board")?.revision, rev);
    let patch = json!({"components":{"t":{"data":{"value":17}}}});
    w.draw(&id, task, patch.clone()).await?;
    let next = rx.try_recv()?;
    assert_eq!(next.revision, rev + 1);
    assert_eq!(
        next.scene.as_ref().ok_or("scene")?["components"]["t"]["data"],
        json!({"label":"Latency","unit":"ms","value":17})
    );
    w.release(owner, None).await;
    assert!(w.sessions[&id].can_write(task));
    db.update_run_status(&id, RunStatus::Succeeded, Some("answer"), None, None)?;
    assert!(w.draw(&id, task, patch.clone()).await.is_err());
    w.event(0, PushEvent::RunUpdated(db.get_run(&id)?), false)
        .await;
    assert!(!w.sessions[&id].can_write(task));
    assert_eq!(
        w.sessions[&id].board.drawing_state,
        Some(DrawingState::Finalizing)
    );
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    s.task.take().ok_or("expected pending task")?.abort();
    let last = assign(s, true)?;
    assert!(w.draw(&id, task, patch.clone()).await.is_err());
    w.draw(&id, last, json!({"components":{"t":{"data":{"value":23}}}}))
        .await?;
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    s.end_drawing(None);
    w.flush(&id).await;
    assert!(!w.sessions.contains_key(&id));
    assert!(w.draw(&id, last, patch).await.is_err());
    let loaded = Session::load(db, &id)?;
    assert_eq!(loaded.board.drawing_state, Some(DrawingState::Finished));
    assert!(loaded.drawing.is_none());
    assert_eq!(
        loaded.board.scene.ok_or("scene")?["components"]["t"]["data"]["value"],
        23
    );
    h.shutdown().await;
    Ok(())
}

#[test]
fn drawing_cooldown_defaults_to_one_second_and_respects_override() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("run-board.json");
    assert_eq!(draw_cooldown(dir.path()), Duration::from_secs(1));
    std::fs::write(&path, r#"{"cooldown_secs":7}"#)?;
    assert_eq!(draw_cooldown(dir.path()), Duration::from_secs(7));
    std::fs::write(&path, r#"{"cooldown_secs":0}"#)?;
    assert_eq!(draw_cooldown(dir.path()), Duration::from_secs(1));
    Ok(())
}

#[tokio::test]
async fn merge_cooldown_terminal_retry_and_cancellation() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let db = &h.state.store;
    let (_, id, node) = seed_with_mode(db, Some(true))?;
    let mut s = Session::load(db, &id)?;
    assert!(s.draw_due().is_none());
    let d = s.drawing.as_mut().ok_or("missing drawing")?;
    d.push(json!({"progress":"first"}), true);
    d.push(json!({"progress":"first"}), true);
    let first = d.due.ok_or("expected due time")?;
    d.cache("test".into(), "a".repeat(BOARD_DETAIL_MAX_BYTES));
    assert_eq!(d.pending, 2);
    assert_eq!(d.due, Some(first));
    let input = d.input(&s.ctx, &s.board);
    assert!(input.contains("truncated") && !input.contains("hidden prompt"));
    assert!(s.draw_due().is_none());
    let next = Instant::now() + draw_cooldown(dir.path());
    s.next = Some(next);
    s.drawing
        .as_mut()
        .ok_or("missing drawing")?
        .push(json!({"progress":"more"}), true);
    assert_eq!(s.draw_due(), Some(next));
    let task = assign(&mut s, false)?;
    assert!(s.draw_due().is_none());
    s.source(Source {
        node,
        attempt: db.list_run_nodes_for_run(&id)?[0].attempt_epoch + 1,
        options: Default::default(),
    });
    assert!(!s.can_write(task));
    assert!(
        s.drawing
            .as_ref()
            .ok_or("missing drawing")?
            .detail("test")
            .is_none()
    );
    let mut r = db.get_run(&id)?;
    r.status = RunStatus::Failed;
    s.native_status(&r);
    assert!(s.draw_due().ok_or("expected final call")? < next);
    for attempt in 1..=2 {
        let d = s.drawing.as_mut().ok_or("missing drawing")?;
        d.final_attempts = attempt;
        d.final_call = true;
        s.drawn(Err("drawing_timeout".into()));
        assert_eq!(s.draw_due().is_some(), attempt == 1);
    }
    assert_eq!(s.board.drawing_error.as_deref(), Some("drawing_timeout"));
    let mut s = Session::load(db, &id)?;
    let task = assign(&mut s, false)?;
    r.status = RunStatus::Cancelled;
    s.native_status(&r);
    assert!(!s.can_write(task) && s.draw_due().is_none() && s.drawing.is_none());
    h.shutdown().await;
    Ok(())
}

#[test]
fn a_named_long_action_can_start_the_first_picture_and_late_evidence_is_ignored() -> TestResult {
    let mut d = Drawing {
        source: Some(Source {
            node: "n".into(),
            attempt: 2,
            options: Default::default(),
        }),
        ..Default::default()
    };
    let mut event: legato_protocol::RunActivityEvent = serde_json::from_value(json!({
        "id":"act","run_id":"r","thread_id":"t","node_id":"n","kind":"tool_started",
        "tool_title":"读取主卷容量和可用空间","tool_call_id":"disk","label":"js","status":"running",
        "attempt_epoch":1,"created_at":1
    }))?;
    d.activity(&event);
    assert!(d.due.is_none());
    event.attempt_epoch = Some(2);
    d.activity(&event);
    assert!(d.due.is_some());
    event.kind = Kind::ToolFinished;
    event.tool_title = None;
    event.status = Some("completed".into());
    d.activity(&event);
    assert_eq!(d.pending, 1);
    assert_eq!(d.recent[0]["action"], "读取主卷容量和可用空间");
    let answer = format!("{}\nsecret=abcd\n最终可用 48 GB", "目录\n".repeat(23));
    let text = model::clean_answer(&answer, INPUT);
    assert!(text.ends_with("48 GB") && !text.contains("abcd"));
    Ok(())
}
