use super::super::tests::seed_with_mode;
use super::*;
use crate::infra::small_model::test_support::{TestResult, daemon};

fn assign(s: &mut Session, final_call: bool) -> TestResult<tokio::task::Id> {
    let task = tokio::spawn(std::future::pending::<()>());
    s.task = Some(task.abort_handle());
    let d = s.drawing.as_mut().ok_or("missing drawing")?;
    d.deadline = Some(Instant::now() + DRAW_TIMEOUT);
    d.final_call = final_call;
    Ok(task.id())
}

fn worker(h: &crate::DaemonHandle, home: &std::path::Path) -> Worker {
    Worker {
        db: h.state.store.clone(),
        model: h.state.small_model.clone(),
        publisher: h.state.publisher.clone(),
        runtime: Runtime::new(
            h.state.board_tx.clone(),
            h.state.agents.clone(),
            h.state.gateway.clone(),
            home,
        ),
        sessions: HashMap::new(),
        sources: HashMap::new(),
        jobs: JoinSet::new(),
        draw_jobs: JoinSet::new(),
    }
}

#[tokio::test]
async fn codex_scene_is_durable_without_watchers_and_rejected_writes_are_invisible() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let db = &h.state.store;
    let (_, id, node) = seed_with_mode(db, Some(true))?;
    let mut w = worker(&h, dir.path());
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
    let rev = w.draw(&id, task, Ok(initial)).await?;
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
        assert!(w.draw(&id, task, Ok(bad)).await.is_err());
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
    w.draw(&id, task, Ok(patch.clone())).await?;
    let next = rx.try_recv()?;
    assert_eq!(next.revision, rev + 1);
    assert_eq!(
        next.scene.as_ref().ok_or("scene")?["components"]["t"]["data"],
        json!({"label":"Latency","unit":"ms","value":17})
    );
    w.release(owner, None).await;
    assert!(w.sessions[&id].can_write(task));
    db.update_run_status(&id, RunStatus::Succeeded, Some("answer"), None, None)?;
    assert!(w.draw(&id, task, Ok(patch.clone())).await.is_err());
    w.event(0, PushEvent::RunUpdated(db.get_run(&id)?), false)
        .await;
    assert!(!w.sessions[&id].can_write(task));
    assert_eq!(
        w.sessions[&id].board.drawing_state,
        Some(DrawingState::Finalizing)
    );
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    assert!(
        s.task.is_none(),
        "finishing must preempt an already visible stream"
    );
    assert!(s.draw_due().is_some_and(|t| t <= Instant::now()));
    let last = assign(s, true)?;
    assert!(w.draw(&id, task, Ok(patch.clone())).await.is_err());
    w.draw(
        &id,
        last,
        Ok(json!({"components":{"t":{"data":{"value":23}}}})),
    )
    .await?;
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    s.end_drawing(None);
    w.flush(&id).await;
    assert!(!w.sessions.contains_key(&id));
    assert!(w.draw(&id, last, Ok(patch)).await.is_err());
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

// Step through real worker writes without starting a Codex process or sleeping.
fn begin(w: &mut Worker, id: &str) -> TestResult<(tokio::task::Id, Value)> {
    let s = w.sessions.get_mut(id).ok_or("missing session")?;
    let d = s.drawing.as_mut().ok_or("missing drawing")?;
    let final_call = d.final_input.is_some();
    let input = serde_json::from_str(&d.input(&s.ctx, &s.board))?;
    s.next = Some(Instant::now() + w.runtime.cooldown);
    Ok((assign(s, final_call)?, input))
}

fn finish(w: &mut Worker, id: &str, result: Result<(), String>) -> TestResult {
    let s = w.sessions.get_mut(id).ok_or("missing session")?;
    s.task.take().ok_or("missing task")?.abort();
    s.drawn(result);
    Ok(())
}

fn metric(value: Value) -> Value {
    json!({"layout":"t","components":{"t":{"type":"metric","data":{"label":"已扫描","value":value}}}})
}

#[tokio::test]
async fn first_picture_rejection_immediately_repairs_only_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let mut w = worker(&h, dir.path());
    let (_, id, _) = seed_with_mode(&w.db, Some(true))?;
    w.input(&id, BoardInput::Start).await;
    for attempt in 0..2 {
        let (task, input) = begin(&mut w, &id)?;
        assert_eq!(input.get("current_board"), Some(&Value::Null));
        if attempt == 1 {
            assert_eq!(input["errors"][0]["path"], "components.t.data.value");
            assert!(
                input["errors"][0]["reason"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty())
            );
        }
        let err = w.draw(&id, task, Ok(metric(json!("12 个")))).await;
        assert_eq!(err, Err("drawing_rejected".into()));
        finish(&mut w, &id, err.map(|_| ()))?;
        let s = &w.sessions[&id];
        assert!(s.board.scene.is_none());
        if attempt == 0 {
            assert!(s.draw_due().is_some_and(|due| due <= Instant::now()));
        } else {
            assert!(s.draw_due().is_none());
            assert!(s.board.drawing_error.is_some());
        }
    }
    h.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn only_unresolved_errors_trigger_repair_with_committed_scene_and_pending_events()
-> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let mut w = worker(&h, dir.path());
    let (_, id, node) = seed_with_mode(&w.db, Some(true))?;
    w.input(&id, BoardInput::Start).await;

    let (task, _) = begin(&mut w, &id)?;
    w.draw(&id, task, Ok(metric(json!(12)))).await?;
    let bad = json!({"components":{"t":{"data":{"value":"14 个"}}}});
    assert_eq!(
        w.draw(&id, task, Ok(bad.clone())).await,
        Err("partial_drawing".into())
    );
    w.draw(
        &id,
        task,
        Ok(json!({"components":{"t":{"data":{"value":14}}}})),
    )
    .await?;
    finish(&mut w, &id, Ok(()))?;
    assert!(w.sessions[&id].draw_due().is_none());
    assert!(w.sessions[&id].board.drawing_error.is_none());

    let (task, _) = begin(&mut w, &id)?;
    assert_eq!(
        w.draw(&id, task, Ok(bad.clone())).await,
        Err("partial_drawing".into())
    );
    w.draw(
        &id,
        task,
        Ok(json!({"components":{"t":{"data":{"unit":"个"}}}})),
    )
    .await?;
    let attempt = w.db.get_run_node(&node)?.attempt_epoch;
    w.input(
        &id,
        BoardInput::Public {
            node,
            attempt,
            text: "最新扫描进展".into(),
        },
    )
    .await;
    assert!(w.sessions[&id].draw_due().is_none());
    finish(&mut w, &id, Ok(()))?;
    assert!(
        w.sessions[&id]
            .draw_due()
            .is_some_and(|due| due <= Instant::now())
    );
    let (repair, input) = begin(&mut w, &id)?;
    assert_eq!(input["errors"][0]["path"], "components.t.data.value");
    assert_eq!(
        input["current_board"]["components"]["t"]["data"],
        json!({"label":"已扫描","value":14,"unit":"个"})
    );
    assert!(
        input["events"]
            .as_array()
            .ok_or("events")?
            .iter()
            .any(|e| e["progress"] == "最新扫描进展")
    );
    assert_eq!(
        w.draw(&id, repair, Ok(bad)).await,
        Err("partial_drawing".into())
    );
    finish(&mut w, &id, Ok(()))?;
    let s = &w.sessions[&id];
    assert!(s.draw_due().is_none());
    assert_eq!(s.board.drawing_error.as_deref(), Some("partial_drawing"));
    assert_eq!(s.board.scene.as_ref(), Some(&input["current_board"]));
    h.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn repeated_live_steers_preempt_streams_and_reject_late_writes() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let mut w = worker(&h, dir.path());
    let (_, id, _) = seed_with_mode(&w.db, Some(true))?;
    w.input(&id, BoardInput::Start).await;
    let (mut task, _) = begin(&mut w, &id)?;
    w.draw(&id, task, Ok(metric(json!(12)))).await?;
    for _ in 0..2 {
        assert_eq!(
            w.draw(&id, task, Err("invalid JSON".into())).await,
            Err("partial_drawing".into())
        );
        w.input(&id, BoardInput::Steer("只检查缓存".into())).await;
        assert!(
            w.sessions[&id]
                .draw_due()
                .is_some_and(|due| due <= Instant::now())
        );
        let (new_task, input) = begin(&mut w, &id)?;
        assert_eq!(input["latest_user_update"], "只检查缓存");
        assert_eq!(input["current_board"], metric(json!(12)));
        assert!(input.get("errors").is_none());
        assert_eq!(
            w.draw(&id, task, Ok(metric(json!(99)))).await,
            Err("inactive_board".into())
        );
        task = new_task;
    }
    finish(&mut w, &id, Ok(()))?;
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
        s.drawing.as_mut().ok_or("missing drawing")?.final_call = true;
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

/// Supply an actual rejection and a committed snapshot, then verify the real
/// drawing thread can correct the metric and extend the same board, in one turn.
#[tokio::test]
#[ignore = "uses the signed-in Codex CLI and real quota"]
async fn live_stream_repair() -> TestResult {
    let dir = tempfile::tempdir()?;
    let h = daemon(dir.path()).await?;
    let mut w = worker(&h, dir.path());
    let (_, id, _) = seed_with_mode(&w.db, Some(true))?;
    w.input(&id, BoardInput::Start).await;
    let (first, _) = begin(&mut w, &id)?;
    w.draw(&id, first, Ok(metric(json!(100)))).await?;
    let invalid = json!({"components":{"t":{"data":{"value":"5688972 个"}}}});
    assert_eq!(
        w.draw(&id, first, Ok(invalid)).await,
        Err("partial_drawing".into())
    );
    finish(&mut w, &id, Ok(()))?;
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    s.ctx.goal = "请先在原指标展示最新文件数并保留原 ID，再补充一张独立的分类占用对比图。".into();
    let d = s.drawing.as_mut().ok_or("missing drawing")?;
    d.push(json!({"progress":"只读扫描本次已扫描 5688972 个文件，开发缓存 50.4 GB、安装包 25.9 GB、虚拟机 148 GB。未清理。"}), true);
    let input = d.input(&s.ctx, &s.board);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let start = Instant::now();
    let run = id.clone();
    let job = tokio::spawn(async move {
        let opts = DrawingOptions {
            model: std::env::var("LEGATO_DRAWING_MODEL").ok(),
            ..Default::default()
        };
        let mut agent = DrawingAgent::launch(std::path::Path::new("codex"), &opts, None).await?;
        agent.turn(&tx, &run, &input).await
    });
    let deadline = start + DRAW_TIMEOUT;
    s.task = Some(job.abort_handle());
    d.deadline = Some(deadline);
    let mut frames = 0;
    while let Some(cmd) = tokio::time::timeout_at(deadline, rx.recv()).await? {
        let Command::Draw {
            run,
            task,
            patch,
            reply,
        } = cmd
        else {
            return Err("unexpected command".into());
        };
        let result = w.draw(&run, task, patch).await;
        if result.is_ok() {
            frames += 1;
            eprintln!("repair frame {frames} saved at {:?}", start.elapsed());
        }
        assert!(reply.send(result).is_ok());
    }
    job.await??;
    eprintln!("repair turn finished at {:?}", start.elapsed());
    let s = w.sessions.get_mut(&id).ok_or("missing session")?;
    s.drawn(Ok(()));
    assert!(s.draw_due().is_none() && s.board.drawing_error.is_none());
    let components = &s.board.scene.as_ref().ok_or("missing scene")?["components"];
    assert_eq!(components["t"]["data"]["value"], 5688972);
    assert!(components.as_object().is_some_and(|c| c.len() >= 2));
    h.shutdown().await;
    Ok(())
}
